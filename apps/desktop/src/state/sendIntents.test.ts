import { describe, expect, it } from "vitest";

import type { PendingSendRecord } from "../bridge/pendingSendsBridge";

import {
  PENDING_SEND_INTENT_MAX_BYTES,
  decodeSendIntent,
  encodeSendIntent,
  planHydration,
  type SendIntent,
  type SpaceReference,
} from "./sendIntents";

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
    ["a later version", JSON.stringify({ v: 3, kind: "direct", peerAccountId: PEER, text: "hi" })],
    [
      "a compact reference naming no target",
      JSON.stringify({ v: 2, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#general", refs: { to: [], at: [0, 8, 0] } }),
    ],
    [
      "a compact reference of an unknown kind",
      JSON.stringify({ v: 2, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#general", refs: { to: [`x${CHANNEL}`], at: [0, 8, 0] } }),
    ],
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

  it("plans readable rows per queue in their order and state, once each, listing what does not read", () => {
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

/** A channel message of `count` picks of the same channel, as the "#" picker writes them. */
function repeatedPicks(count: number): SendIntent {
  const references: SpaceReference[] = Array.from({ length: count }, (_, index) => ({
    start: index * 6, end: index * 6 + 5, kind: "channel", id: CHANNEL,
  }));
  return { kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#news ".repeat(count).trimEnd(), references };
}

function bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

describe("what the intent writer keeps always reads back (G0 finding 5)", () => {
  it("keeps a channel message with 544 picks of one channel within the native bound", () => {
    // 543 such picks took exactly 64 KiB in version 1; a 544th was refused by the native store.
    for (const count of [543, 544, 666]) {
      const intent = repeatedPicks(count);
      const encoded = encodeSendIntent(intent);
      expect(bytes(encoded)).toBeLessThan(PENDING_SEND_INTENT_MAX_BYTES / 4);
      expect(decodeSendIntent(encoded)).toEqual(intent);
    }
  });

  it("keeps the longest message the composer allows with every channel span picked in it", () => {
    // 4,000 characters of adjacent two-character picks: 1,334 picks of 400 channels and 666 of as many
    // people. Every channel span stays (a private one is redacted by it); past the bound, the people
    // beyond the 16 one signed message names are left out, as the signed message leaves them out.
    const count = 2_000;
    const references: SpaceReference[] = Array.from({ length: count }, (_, index) => ({
      start: index * 2, end: index * 2 + 2, kind: index % 3 === 0 ? "member" : "channel",
      id: index % 3 === 0 ? index.toString(16).padStart(64, "f") : (index % 400).toString(16).padStart(64, "0"),
    }));
    const intent: SendIntent = {
      kind: "space", spaceId: SPACE, channelId: CHANNEL, thread: MENTIONED, text: "#c".repeat(count), references,
      mentions: Array(8).fill(MENTIONED), replyTo: { ...REPLY, excerpt: "\u0001".repeat(120) },
    };
    const encoded = encodeSendIntent(intent);
    expect(bytes(encoded)).toBeLessThanOrEqual(PENDING_SEND_INTENT_MAX_BYTES);
    const decoded = decodeSendIntent(encoded);
    const channels = references.filter((reference) => reference.kind === "channel");
    const people = references.filter((reference) => reference.kind === "member").slice(0, 16);
    expect(decoded).toEqual({
      ...intent,
      references: [...channels, ...people].sort((left, right) => left.start - right.start),
    });
  });

  it("refuses a draft naming more distinct channels than the bound holds, rather than keeping fewer spans", () => {
    const count = 2_000;
    const references: SpaceReference[] = Array.from({ length: count }, (_, index) => ({
      start: index * 2, end: index * 2 + 2, kind: "channel", id: index.toString(16).padStart(64, "0"),
    }));
    expect(() => encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#c".repeat(count), references }))
      .toThrow(expect.objectContaining({ code: "packet_payload_too_large" }));
  });

  it("refuses an intent past the native bound instead of keeping one the store refuses, and keeps one at it", () => {
    const base = encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "x" });
    const fill = PENDING_SEND_INTENT_MAX_BYTES - bytes(base) + 1;
    const exact = encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "x".repeat(fill) });
    expect(bytes(exact)).toBe(PENDING_SEND_INTENT_MAX_BYTES);
    expect(decodeSendIntent(exact)).toEqual({ kind: "direct", peerAccountId: PEER, text: "x".repeat(fill) });
    expect(() => encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "x".repeat(fill + 1) }))
      .toThrow(expect.objectContaining({ code: "packet_payload_too_large" }));
  });

  it.each<[string, SendIntent]>([
    ["an empty text", { kind: "direct", peerAccountId: PEER, text: "" }],
    ["a bad peer", { kind: "direct", peerAccountId: "peer", text: "hi" }],
    ["a bad thread", { kind: "space", spaceId: SPACE, channelId: CHANNEL, thread: "t", text: "hi" }],
    ["a bad mention", { kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "hi", mentions: ["ada"] }],
    ["a malformed reply", { kind: "direct", peerAccountId: PEER, text: "hi", replyTo: { ...REPLY, targetId: "" } }],
  ])("refuses to keep %s its reader would refuse", (_label, intent) => {
    expect(() => encodeSendIntent(intent)).toThrow(expect.objectContaining({ code: "invalid_send_request" }));
  });

  it("reads back everything it writes, whatever the draft", () => {
    let seed = 7;
    const random = (limit: number) => {
      seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
      return seed % limit;
    };
    const ids = [CHANNEL, MENTIONED, PEER, SPACE];
    const kinds = ["channel", "member", "role"] as const;
    const alphabet = ["a", "#", "@", " ", "\n", "\"", "\\", "\u0000", "ç", "😀", "\u2028"];
    for (let round = 0; round < 300; round += 1) {
      const text = Array.from({ length: 1 + random(60) }, () => alphabet[random(alphabet.length)]).join("");
      const references: SpaceReference[] = Array.from({ length: random(12) }, () => {
        const start = random(text.length);
        return { start, end: start + 1 + random(text.length - start), kind: kinds[random(3)]!, id: ids[random(4)]! };
      }).sort((left, right) => left.start - right.start);
      const intent: SendIntent = round % 4 === 0
        ? { kind: "direct", peerAccountId: PEER, text, ...(round % 8 === 0 ? { replyTo: REPLY } : {}) }
        : {
          kind: "space", spaceId: SPACE, channelId: CHANNEL, text,
          ...(round % 3 === 0 ? { thread: MENTIONED } : {}),
          ...(round % 5 === 0 ? { mentions: [MENTIONED, PEER] } : {}),
          ...(references.length === 0 ? {} : { references }),
        };
      expect(decodeSendIntent(encodeSendIntent(intent))).toEqual(intent);
    }
  });

  it("still reads a version 1 row an earlier release kept", () => {
    const references = [{ start: 0, end: 8, kind: "channel" as const, id: CHANNEL }];
    const raw = JSON.stringify({ v: 1, kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#general hi", references });
    expect(decodeSendIntent(raw)).toEqual({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#general hi", references });
  });
});
