import { describe, expect, it } from "vitest";

import type {
  ActivityItemSnapshot,
  ConversationMessageSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import {
  dayDividerFormat,
  dayDividerLabel,
  directDeliveryView,
  directDeliveryViews,
  directMessageKey,
  firstUnreadKey,
  groupDirectMessages,
  groupKeyOf,
  indexActivity,
  messageTimeFormat,
  stabilizeGroups,
} from "./messagesTimelineAdapter";

const PEER = "b".repeat(64);
const BASE = Date.UTC(2026, 8, 25, 12, 0, 0);
const MINUTE = 60_000;

function message(
  seq: number,
  direction: "incoming" | "outgoing",
  minutes: number,
): ConversationMessageSnapshot {
  return {
    direction,
    peerAccountId: PEER,
    deliveryId: `d${seq}`,
    packetId: `p${seq}`,
    createdAtMs: BASE + minutes * MINUTE,
    admittedAtMs: BASE + minutes * MINUTE,
    archiveSeq: String(seq),
    text: `message ${seq}`,
    replyTo: null,
    attachments: [],
  };
}

/** Oldest first in the fixture, newest first as the store holds them. */
function newestFirst(...messages: ConversationMessageSnapshot[]) {
  return [...messages].reverse();
}

const oneDay = () => "day";

function response(overrides: Partial<PacketDeliveryResponse>): PacketDeliveryResponse {
  return {
    revision: 1,
    snapshot: null,
    accountId: "a".repeat(64),
    peerAccountId: PEER,
    deliveryId: "d1",
    packetId: "p1",
    deliveryPath: "direct_receipt",
    receiptVerified: false,
    outboxPending: false,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
    ...overrides,
  };
}

describe("groupDirectMessages", () => {
  it("groups one direction within five minutes, oldest first, keyed by the first message", () => {
    const groups = groupDirectMessages(
      newestFirst(
        message(1, "incoming", 0),
        message(2, "incoming", 4),
        message(3, "outgoing", 5),
        message(4, "outgoing", 6),
        message(5, "incoming", 7),
      ),
      null,
      oneDay,
    );
    expect(groups.map((group) => [group.key, group.own, group.messages.length])).toEqual([
      ["d1", false, 2],
      ["d3", true, 2],
      ["d5", false, 1],
    ]);
  });

  it("starts a new group after five minutes from the group's first message", () => {
    const groups = groupDirectMessages(
      newestFirst(message(1, "incoming", 0), message(2, "incoming", 3), message(3, "incoming", 6)),
      null,
      oneDay,
    );
    expect(groups.map((group) => group.key)).toEqual(["d1", "d3"]);
  });

  it("opens a group at the first unread message so the divider sits between groups", () => {
    const groups = groupDirectMessages(
      newestFirst(message(1, "incoming", 0), message(2, "incoming", 1), message(3, "incoming", 2)),
      "d2",
      oneDay,
    );
    expect(groups.map((group) => group.key)).toEqual(["d1", "d2"]);
    expect(groupKeyOf(groups, "d3")).toBe("d2");
    expect(groupKeyOf(groups, null)).toBeNull();
  });

  it("never spans two calendar days", () => {
    const groups = groupDirectMessages(
      newestFirst(message(1, "incoming", 0), message(2, "incoming", 1)),
      null,
      (time) => (time < BASE + MINUTE ? "monday" : "tuesday"),
    );
    expect(groups).toHaveLength(2);
  });
});

describe("firstUnreadKey", () => {
  it("keeps a newer unread message when older backfill has a higher local archive sequence", () => {
    const newer = message(1, "incoming", 3);
    const backfill = message(100, "incoming", 1);
    expect(firstUnreadKey([newer, backfill], null, BASE + 2 * MINUTE)).toBe("d1");
    expect(firstUnreadKey([newer, backfill], "1", BASE + 2 * MINUTE)).toBeNull();
    expect(firstUnreadKey([newer, backfill], null, null)).toBe("d1");
  });
  it("is the oldest incoming message past the read mark", () => {
    const history = newestFirst(
      message(1, "incoming", 0),
      message(2, "outgoing", 1),
      message(3, "incoming", 2),
      message(4, "incoming", 3),
    );
    expect(firstUnreadKey(history, "2")).toBe("d3");
    expect(firstUnreadKey(history, null)).toBe("d1");
    expect(firstUnreadKey(history, "4")).toBeNull();
  });

  it("compares archive sequences as decimals, not strings", () => {
    const history = newestFirst(message(9, "incoming", 0), message(10, "incoming", 1));
    expect(firstUnreadKey(history, "9")).toBe("d10");
  });

  it("ignores the reader's own messages", () => {
    expect(firstUnreadKey(newestFirst(message(1, "outgoing", 0)), null)).toBeNull();
  });
});

function activity(state: string, overrides: Partial<ActivityItemSnapshot> = {}): ActivityItemSnapshot {
  return {
    deliveryId: "d1",
    packetId: "p1",
    direction: "outgoing",
    packetKind: "generic",
    peerAccountId: PEER,
    state,
    ...overrides,
  } as ActivityItemSnapshot;
}

const NO_ACTIVITY = indexActivity([]);

describe("directDeliveryView", () => {
  const own = message(1, "outgoing", 0);

  it("shows nothing on another person's message", () => {
    expect(directDeliveryView(message(1, "incoming", 0), response({}), NO_ACTIVITY)).toBeNull();
  });

  it("shows nothing when the projection has no facts", () => {
    expect(directDeliveryView(own, undefined, NO_ACTIVITY)).toBeNull();
  });

  it("says delivered only for a verified receipt, with no actions", () => {
    expect(directDeliveryView(own, response({ receiptVerified: true }), NO_ACTIVITY)).toEqual({
      tick: "delivered",
      label: "delivered",
      actionable: false,
      resendable: false,
    });
  });

  it("maps mailbox custody to Sent", () => {
    const view = directDeliveryView(own, response({ deliveryPath: "mailbox_submitted" }), NO_ACTIVITY);
    expect(view?.tick).toBe("sent");
    expect(view?.label).toBe("sent");
  });

  it("offers Retry and Cancel while the activity is pending", () => {
    expect(directDeliveryView(own, undefined, indexActivity([activity("retrying")]))).toEqual({
      tick: "sending",
      label: "sending",
      actionable: true,
      resendable: false,
    });
  });

  it("offers only Send again on a failed delivery (never-brick R4)", () => {
    expect(directDeliveryView(own, undefined, indexActivity([activity("failed")]))).toEqual({
      tick: "failed",
      label: "notDelivered",
      actionable: false,
      resendable: true,
    });
  });

  it("shows sent, not delivered, for an unverified send whose activity says sent", () => {
    const index = indexActivity([activity("sent")]);
    expect(directDeliveryView(own, response({ receiptVerified: false }), index)).toEqual({
      tick: "sent",
      label: "sent",
      actionable: false,
      resendable: false,
    });
    expect(directDeliveryView(own, undefined, index)?.tick).toBe("sent");
  });

  it("says delivered when the activity holds a verified receipt", () => {
    expect(directDeliveryView(own, undefined, indexActivity([activity("received")]))?.tick).toBe(
      "delivered",
    );
  });

  it("matches the activity by packet id when the delivery id differs", () => {
    const index = indexActivity([activity("failed", { deliveryId: "other" })]);
    expect(directDeliveryView(own, undefined, index)?.tick).toBe("failed");
  });
});

describe("indexActivity", () => {
  it("keeps only outgoing generic packets, per peer", () => {
    const index = indexActivity([
      activity("retrying"),
      activity("retrying", { deliveryId: "d2", packetId: "p2", direction: "incoming" }),
      activity("retrying", { deliveryId: "d3", packetId: "p3", peerAccountId: "c".repeat(64) }),
    ]);
    expect(index.get(`d:${PEER}:d1`)?.state).toBe("retrying");
    expect(index.get(`p:${PEER}:p2`)).toBeUndefined();
    expect(index.get(`d:${PEER}:d3`)).toBeUndefined();
  });
});

describe("directDeliveryViews", () => {
  it("builds a view for each own message with facts, in one pass", () => {
    const history = newestFirst(message(1, "outgoing", 0), message(2, "incoming", 1), message(3, "outgoing", 2));
    const views = directDeliveryViews(
      history,
      { d3: response({ deliveryId: "d3", packetId: "p3", receiptVerified: true }) },
      indexActivity([activity("retrying")]),
    );
    expect([...views.keys()].sort()).toEqual(["d1", "d3"]);
    expect(views.get("d1")?.tick).toBe("sending");
    expect(views.get("d3")?.tick).toBe("delivered");
  });
});

describe("stabilizeGroups", () => {
  it("keeps the previous object of every unchanged group", () => {
    const history = newestFirst(message(1, "incoming", 0), message(2, "outgoing", 1));
    const first = groupDirectMessages(history, null, oneDay);
    const next = groupDirectMessages(
      newestFirst(message(1, "incoming", 0), message(2, "outgoing", 1), message(3, "outgoing", 2)),
      null,
      oneDay,
    );
    const stable = stabilizeGroups(first, next);
    expect(stable[0]).toBe(first[0]);
    expect(stable[1]).not.toBe(first[1]);
    expect(stable[1].messages).toHaveLength(2);
  });

  it("returns the new groups when there were none", () => {
    const next = groupDirectMessages(newestFirst(message(1, "incoming", 0)), null, oneDay);
    expect(stabilizeGroups([], next)).toBe(next);
  });

  it("updates a mounted row for late metadata and poster pairing even with unchanged file ids and states", () => {
    const file = { contentId: "c".repeat(64), fileName: "photo", mediaType: "application/octet-stream",
      plaintextBytes: 0, state: "not_downloaded" as const, failure: null, fetchCancelId: null };
    const groups = (patch: Partial<typeof file>, paired = false) => groupDirectMessages(newestFirst({
      ...message(1, "incoming", 0),
      attachments: [{ ...file, ...patch }, { ...file, contentId: "e".repeat(64) }],
      videoPosters: paired ? [{ video: 0, poster: 1 }] : undefined,
    }), null, oneDay);
    const first = groups({});
    for (const patch of [{ fileName: "photo.png" }, { mediaType: "image/png" }, { plaintextBytes: 42 }]) {
      const next = groups(patch);
      expect(stabilizeGroups(first, next)[0]).toBe(next[0]);
      expect(next[0]?.key).toBe(first[0]?.key);
    }
    const paired = groups({}, true);
    expect(stabilizeGroups(first, paired)[0]).toBe(paired[0]);
    expect(stabilizeGroups(paired, groups({}, true))[0]).toBe(paired[0]);
  });

  it("lets a file that changed state reach its row: a group whose files stand differently is new (test round 1, T29h)", () => {
    const file = (state: "not_downloaded" | "available") => ({
      contentId: "c".repeat(64),
      fileName: "report.pdf",
      mediaType: "application/pdf",
      plaintextBytes: 10,
      state,
      failure: null,
      fetchCancelId: null,
    });
    const withFile = (state: "not_downloaded" | "available") => ({
      ...message(1, "incoming", 0),
      attachments: [file(state)],
    });
    const first = groupDirectMessages(newestFirst(withFile("not_downloaded")), null, oneDay);
    const refreshed = groupDirectMessages(newestFirst(withFile("available")), null, oneDay);
    expect(stabilizeGroups(first, refreshed)[0]).toBe(refreshed[0]);
    const again = groupDirectMessages(newestFirst(withFile("not_downloaded")), null, oneDay);
    expect(stabilizeGroups(first, again)[0]).toBe(first[0]);
  });
});

describe("resolved reply refreshes", () => {
  it("keeps equal quotes stable, but replaces edited, deleted and newly resolved quotes", () => {
    const reply = { deliveryId: "original", state: "available" as const,
      authorAccountId: PEER, excerpt: "before", mentionsReader: false };
    const groups = (replyTo: ConversationMessageSnapshot["replyTo"]) =>
      groupDirectMessages([{ ...message(2, "incoming", 0), replyTo }], null, oneDay);
    const original = groups(reply);
    expect(stabilizeGroups(original, groups({ ...reply }))[0]).toBe(original[0]);
    for (const changed of [{ ...reply, excerpt: "edited" },
      { ...reply, state: "missing" as const, excerpt: null, authorAccountId: null }, null]) {
      const next = groups(changed);
      expect(stabilizeGroups(original, next)[0]).toBe(next[0]);
    }
  });
});

describe("labels", () => {
  it("keys a message by its delivery id", () => {
    expect(directMessageKey(message(7, "incoming", 0))).toBe("d7");
  });

  it("names today and yesterday, else the date", () => {
    const now = new Date(2026, 8, 25, 18, 0).getTime();
    const copy = { today: "Today", yesterday: "Yesterday" };
    const format = dayDividerFormat("en");
    expect(dayDividerLabel(new Date(2026, 8, 25, 9, 0).getTime(), now, format, copy)).toBe("Today");
    expect(dayDividerLabel(new Date(2026, 8, 24, 23, 0).getTime(), now, format, copy)).toBe("Yesterday");
    expect(dayDividerLabel(new Date(2026, 8, 20, 9, 0).getTime(), now, format, copy)).toContain("September");
  });

  it("formats times as the mockups do: 24-hour in every locale", () => {
    const time = new Date(2026, 8, 25, 18, 2).getTime();
    expect(messageTimeFormat("en").format(time)).toBe("18:02");
    expect(messageTimeFormat("tr").format(time)).toBe("18:02");
  });
});
