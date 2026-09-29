import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

import { aliasGroupKeys } from "./ScopedChannelTimeline";
import { groupScopedMessages } from "./scopedTimelineAdapter";

const LOCAL = "c".repeat(64);
const PEER = "d".repeat(64);
const BASE = new Date(2026, 8, 25, 12, 0).getTime();

function message(id: string, author: string, atMs: number): ScopedMessage {
  return {
    messageId: id,
    createOperationId: `op-${id}`,
    authorAccountId: author,
    authorDeviceId: "e".repeat(64),
    createdAtMs: atMs,
    edited: false,
    content: { kind: "available", text: id, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

describe("a confirmed send keeps its pending row's place (MC3 finding F2)", () => {
  it("gives the group a confirmed message opens its pending row's key, so the timeline sees no new group", () => {
    const none: ReadonlySet<string> = new Set();
    // Pending: the reader's message after a peer's, under its local id.
    const pendingGroups = groupScopedMessages(
      [message("local-1", LOCAL, BASE + 1_000), message("p1", PEER, BASE)],
      null,
      none,
    );
    // Confirmed: the backend's id, aliased back to the local id.
    const confirmedGroups = aliasGroupKeys(
      groupScopedMessages([message("m1", LOCAL, BASE + 1_100), message("p1", PEER, BASE)], null, none),
      new Map([["m1", "local-1"]]),
    );
    expect(pendingGroups.map((group) => group.key)).toEqual(["p1", "local-1"]);
    expect(confirmedGroups.map((group) => group.key)).toEqual(["p1", "local-1"]);
  });

  it("leaves every other group as it is", () => {
    const groups = groupScopedMessages([message("p1", PEER, BASE)], null, new Set());
    expect(aliasGroupKeys(groups, new Map())).toBe(groups);
    expect(aliasGroupKeys(groups, new Map([["x", "y"]]))[0]).toBe(groups[0]);
  });
});
