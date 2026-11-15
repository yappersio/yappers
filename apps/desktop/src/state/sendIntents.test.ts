import { describe, expect, it } from "vitest";

import type { PendingSendRecord } from "../bridge/pendingSendsBridge";

import { decodeSendIntent, encodeSendIntent, planHydration, type SendIntent } from "./sendIntents";

const PEER = "1".repeat(64);
const SPACE = "2".repeat(64);
const CHANNEL = "3".repeat(64);
const MENTIONED = "4".repeat(64);
const REPLY = {
  targetId: "9".repeat(32),
  authorAccountId: PEER,
  authorName: "Ada",
  own: false,
  excerpt: "the question",
  hasAttachments: false,
};

function record(
  requestId: string,
  intent: string,
  state: "queued" | "failed" = "queued",
  errorCode: string | null = null,
): PendingSendRecord {
  return { requestId, intent, state, errorCode, createdAtMs: 7 };
}

describe("send intents (FE-02)", () => {
  it("read back exactly what was written", () => {
    const intents: SendIntent[] = [
      { kind: "direct", peerAccountId: PEER, text: "hi" },
      { kind: "direct", peerAccountId: PEER, text: "answer", replyTo: REPLY },
      { kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "hello @ada", mentions: [MENTIONED] },
      { kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "re", replyTo: REPLY },
    ];
    for (const intent of intents) expect(decodeSendIntent(encodeSendIntent(intent))).toEqual(intent);
  });

  it("a queued send keeps its references across a restart", () => {
    const references = [
      { start: 0, end: 8, kind: "channel" as const, id: CHANNEL },
      { start: 9, end: 13, kind: "member" as const, id: MENTIONED },
    ];
    const intent: SendIntent = {
      kind: "space",
      spaceId: SPACE,
      channelId: CHANNEL,
      text: "#general @ada hi",
      references,
    };
    const plan = planHydration(
      [record("one", encodeSendIntent(intent))],
      (direct) => direct,
      (space) => space,
    );
    expect(plan.space[0]?.target).toEqual(intent);
    expect(plan.space[0]?.target.kind === "space" && plan.space[0].target.references).toEqual(
      references,
    );
  });

  it.each([
    ["not JSON", "{"],
    ["another version", JSON.stringify({ v: 2, kind: "direct", peerAccountId: PEER, text: "hi" })],
    ["an empty text", JSON.stringify({ v: 1, kind: "direct", peerAccountId: PEER, text: "" })],
    ["a bad peer", JSON.stringify({ v: 1, kind: "direct", peerAccountId: "peer", text: "hi" })],
    ["an unknown kind", JSON.stringify({ v: 1, kind: "group", text: "hi" })],
    [
      "too many mentions",
      JSON.stringify({ v: 1, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "hi", mentions: Array(9).fill(MENTIONED) }),
    ],
    [
      "a malformed reply",
      JSON.stringify({ v: 1, kind: "direct", peerAccountId: PEER, text: "hi", replyTo: { targetId: "x" } }),
    ],
    [
      "a reference of an unknown kind",
      JSON.stringify({ v: 1, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#general", references: [{ start: 0, end: 8, kind: "emoji", id: CHANNEL }] }),
    ],
  ])("refuse %s", (_label, raw) => {
    expect(decodeSendIntent(raw)).toBeNull();
  });

  it("plan a restart's rows per queue in their order and state, once each, dropping what does not read", () => {
    const direct = encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "dm" });
    const space = (text: string) => encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text });
    const plan = planHydration(
      [
        record("a1", space("first"), "failed", "scoped_storage_unavailable"),
        record("a2", direct),
        record("a3", "{broken"),
        record("a4", space("second")),
        record("a1", space("first"), "failed", "scoped_storage_unavailable"),
        // A queued row carries no reason even when one was stored.
        record("a5", space("third"), "queued", "stale"),
      ],
      (intent) => ({ peer: intent.peerAccountId }),
      (intent) => ({ channel: intent.channelId }),
    );
    expect(plan.unreadable).toEqual(["a3"]);
    expect(plan.direct).toEqual([
      { requestId: "a2", target: { peer: PEER }, text: "dm", createdAtMs: 7, state: "queued", errorCode: null },
    ]);
    expect(plan.space.map((send) => [send.requestId, send.text, send.state, send.errorCode])).toEqual([
      ["a1", "first", "failed", "scoped_storage_unavailable"],
      ["a4", "second", "queued", null],
      ["a5", "third", "queued", null],
    ]);
  });
});
