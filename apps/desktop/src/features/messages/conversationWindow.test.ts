import { describe, expect, it } from "vitest";

import type {
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";
import {
  appendConversationOlder,
  dropDeletedConversationMessage,
  aroundConversationWindow,
  CONVERSATION_MAX_LOADED_PAGES,
  CONVERSATION_MAX_RETAINED_BYTES,
  CONVERSATION_MAX_RETAINED_MESSAGES,
  CONVERSATION_MIN_RETAINED_MESSAGES,
  conversationRowsStale,
  markConversationChanged,
  mergeConversationAround,
  refreshConversationTail,
  replaceConversationWindow,
  retainedConversationBytes,
} from "./conversationWindow";

describe("conversation window", () => {
  it("replaces a disjoint tail and keeps the returned cursor", () => {
    const cached = replaceConversationWindow(page([message(50), message(49)], "old-cursor"));
    const fresh = page(Array.from({ length: 50 }, (_, i) => message(120 - i)), "new-cursor");
    const refreshed = refreshConversationTail(cached, fresh);
    expect(refreshed.messages.map(row => row.archiveSeq))
      .toEqual(fresh.messages.map(row => row.archiveSeq));
    expect(refreshed.nextBeforeSeq).toBe("new-cursor");
    const older = appendConversationOlder(refreshed, page([message(70), message(69)], "next"));
    expect(older.messages.slice(-2).map(row => row.archiveSeq)).toEqual(["70", "69"]);
  });
  it("drops a confirmed deleted archive row without changing mode or the history cursor", () => {
    const current = aroundConversationWindow({
      ...page([message(20), message(19), message(18)], "18"), hasNewer: true,
    });
    const changed = dropDeletedConversationMessage(current, "delivery-19");
    expect(changed.messages.map((row) => row.archiveSeq)).toEqual(["20", "18"]);
    expect(changed.pages.flat().map((row) => row.archiveSeq)).toEqual(["20", "18"]);
    expect(changed.mode).toBe("archive");
    expect(changed.nextBeforeSeq).toBe("18");
    expect(current.messages).toHaveLength(3);
    expect(dropDeletedConversationMessage(current, "unknown")).toBe(current);
  });
  it("deduplicates and hard-bounds an oversized newest page", () => {
    const messages = Array.from(
      { length: CONVERSATION_MAX_RETAINED_MESSAGES + 2 },
      (_, index) =>
        message(CONVERSATION_MAX_RETAINED_MESSAGES + 2 - index),
    );
    messages.splice(1, 0, {
      ...messages[0],
      deliveryId: "duplicate-delivery",
    });

    const window = replaceConversationWindow({
      ...page(messages, "backend-cursor"),
    });

    expect(window.mode).toBe("tail");
    expect(window.messages).toHaveLength(
      CONVERSATION_MAX_RETAINED_MESSAGES,
    );
    expect(window.messages[0]?.archiveSeq).toBe("802");
    expect(window.nextBeforeSeq).toBe("3");
  });

  it("keeps exact older cursors and enters archive after eight pages", () => {
    let window = replaceConversationWindow(page([message(20)], "cursor-1"));
    for (
      let loaded = 1;
      loaded < CONVERSATION_MAX_LOADED_PAGES;
      loaded += 1
    ) {
      window = appendConversationOlder(
        window,
        page([message(20 - loaded)], `cursor-${loaded + 1}`),
      );
    }
    expect(window.mode).toBe("tail");
    expect(window.pages).toHaveLength(CONVERSATION_MAX_LOADED_PAGES);

    window = appendConversationOlder(
      window,
      page([message(12)], "exclusive-backend-cursor"),
    );

    expect(window.mode).toBe("archive");
    expect(window.pages).toHaveLength(CONVERSATION_MAX_LOADED_PAGES);
    expect(window.messages.map((item) => item.archiveSeq)).toEqual([
      "19",
      "18",
      "17",
      "16",
      "15",
      "14",
      "13",
      "12",
    ]);
    expect(window.nextBeforeSeq).toBe("exclusive-backend-cursor");
  });

  it("deduplicates overlapping older pages without rewriting the cursor", () => {
    const current = replaceConversationWindow(
      page([message(5), message(4)], "4"),
    );
    const window = appendConversationOlder(
      current,
      page(
        [
          message(4),
          { ...message(3), deliveryId: "delivery-4" },
          message(2),
        ],
        "2",
      ),
    );

    expect(window.messages.map((item) => item.archiveSeq)).toEqual([
      "5",
      "4",
      "2",
    ]);
    expect(window.nextBeforeSeq).toBe("2");
  });

  it("advances an empty overlap without consuming a retained page", () => {
    const current = replaceConversationWindow(
      page([message(5), message(4)], "4"),
    );
    const window = appendConversationOlder(
      current,
      page([message(5), message(4)], "3"),
    );

    expect(window.pages).toHaveLength(1);
    expect(window.messages.map((item) => item.archiveSeq)).toEqual(["5", "4"]);
    expect(window.nextBeforeSeq).toBe("3");
  });

  it("bounds tail refresh at the oldest edge with a valid exclusive cursor", () => {
    const current = replaceConversationWindow(
      page(
        Array.from(
          { length: CONVERSATION_MAX_RETAINED_MESSAGES },
          (_, index) => message(900 - index),
        ),
        "101",
      ),
    );
    const refreshed = refreshConversationTail(
      current,
      page(
        Array.from({ length: 51 }, (_, index) => message(950 - index)),
        "900",
      ),
    );

    expect(refreshed.mode).toBe("tail");
    expect(refreshed.messages).toHaveLength(
      CONVERSATION_MAX_RETAINED_MESSAGES,
    );
    expect(refreshed.messages[0]?.archiveSeq).toBe("950");
    expect(refreshed.messages.at(-1)?.archiveSeq).toBe("151");
    expect(refreshed.nextBeforeSeq).toBe("151");
  });

  it("never merges a disjoint newest page into archive mode", () => {
    let archive = replaceConversationWindow(page([message(9)], "9"));
    for (let sequence = 8; sequence >= 1; sequence -= 1) {
      archive = appendConversationOlder(
        archive,
        page([message(sequence)], String(sequence)),
      );
    }
    const refreshed = refreshConversationTail(
      archive,
      page([message(100)], "100"),
    );

    expect(refreshed).toBe(archive);
    expect(refreshed.messages.some((item) => item.archiveSeq === "100")).toBe(
      false,
    );
  });

  it("removes deleted rows when the refreshed page covers the whole conversation", () => {
    const current = replaceConversationWindow(page([message(5), message(4), message(3)], null));
    const refreshed = refreshConversationTail(current, page([message(5), message(3)], null));
    expect(refreshed.messages.map((item) => item.archiveSeq)).toEqual(["5", "3"]);
    expect(refreshConversationTail(refreshed, page([], null)).messages).toEqual([]);
  });

  it("reconciles deletions across page boundaries while retaining unread older history", () => {
    const first = replaceConversationWindow(page([message(6), message(5)], "5"));
    const current = appendConversationOlder(first, page([message(4), message(3)], "3"));
    const refreshed = refreshConversationTail(current, page([message(7), message(5), message(4)], "4"));
    expect(refreshed.messages.map((item) => item.archiveSeq)).toEqual(["7", "5", "4", "3"]);
    expect(refreshed.nextBeforeSeq).toBe("3");
  });

  it("uses creation time before arrival sequence to preserve older late-arriving messages", () => {
    const late = { ...message(99), createdAtMs: 2 };
    const current = replaceConversationWindow(page([message(6), message(5), late], "older"));
    const refreshed = refreshConversationTail(current, page([message(7), message(5)], "5"));
    expect(refreshed.messages.map((item) => item.archiveSeq)).toEqual(["7", "5", "99"]);
  });

  it("stands a page around one message apart while newer ones remain (Show in chat)", () => {
    const apart = aroundConversationWindow({
      ...page([message(20), message(19), message(18)], "18"),
      hasNewer: true,
    });

    expect(apart.mode).toBe("archive");
    expect(apart.messages.map((item) => item.archiveSeq)).toEqual([
      "20",
      "19",
      "18",
    ]);
    expect(apart.nextBeforeSeq).toBe("18");
  });

  it("makes a page around a message that reaches the newest end the ordinary tail", () => {
    const reaching = aroundConversationWindow({
      ...page([message(20), message(19)], null),
      hasNewer: false,
    });

    expect(reaching.mode).toBe("tail");
    expect(reaching.nextBeforeSeq).toBeNull();
  });

  it("deduplicates a refreshed newest page across older page boundaries", () => {
    const first = replaceConversationWindow(
      page([message(5), message(4)], "4"),
    );
    const withOlder = appendConversationOlder(
      first,
      page([message(3), message(2)], "2"),
    );
    const refreshed = refreshConversationTail(
      withOlder,
      page([message(6), message(5), message(4), message(3)], "3"),
    );

    expect(refreshed.messages.map((item) => item.archiveSeq)).toEqual([
      "6",
      "5",
      "4",
      "3",
      "2",
    ]);
    expect(
      new Set(refreshed.messages.map((item) => item.archiveSeq)).size,
    ).toBe(refreshed.messages.length);
  });
});

describe("the page around a DM, merged by position (audit FE-01)", () => {
  /** Rows `from` down to `to`, newest first. */
  const rows = (from: number, to: number) =>
    Array.from({ length: from - to + 1 }, (_, index) => message(from - index));
  const around = (
    messages: ConversationMessageSnapshot[],
    nextBeforeSeq: string | null,
    hasNewer: boolean,
  ) => ({ ...page(messages, nextBeforeSeq), hasNewer });

  it("replaces the rows of its range in place: an edit shows, a deleted DM goes", () => {
    const window = replaceConversationWindow(page(rows(20, 1), null), 1);
    const edited = { ...message(8), text: "edited", editedAtMs: 9 };
    const merged = mergeConversationAround(
      window,
      around([message(10), message(9), edited, message(6), message(5)], "5", true),
      4,
    );
    expect(merged.messages.map((row) => Number(row.archiveSeq))).toEqual(
      [20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10, 9, 8, 6, 5, 4, 3, 2, 1],
    );
    expect(merged.messages.find((row) => row.archiveSeq === "8")).toBe(edited);
    expect(merged.readAt?.get("delivery-8")).toBe(4);
    expect(merged.readAt?.get("delivery-20")).toBe(1);
    expect(merged.nextBeforeSeq).toBeNull();
  });

  it("changes nothing for a page that does not overlap the window (a gap)", () => {
    const window = replaceConversationWindow(page(rows(20, 11), "11"), 1);
    expect(mergeConversationAround(window, around(rows(5, 1), null, true), 2)).toBe(window);
  });

  it("never grows the window past its ends: an archive stays one, its cursor stays", () => {
    const window = aroundConversationWindow(around(rows(15, 6), "6", true), 1);
    expect(window.mode).toBe("archive");
    const edited = { ...message(14), text: "edited" };
    const reachingNewest = around([...rows(18, 15), edited, ...rows(13, 12)], "12", false);
    const merged = mergeConversationAround(window, reachingNewest, 2);
    expect(merged.mode).toBe("archive");
    expect(merged.messages.map((row) => row.archiveSeq)).toEqual(
      ["15", "14", "13", "12", "11", "10", "9", "8", "7", "6"],
    );
    expect(merged.messages[1]).toBe(edited);
    expect(merged.nextBeforeSeq).toBe("6");
    const below = mergeConversationAround(window, around(rows(8, 1), null, true), 3);
    expect(below.messages.at(-1)?.archiveSeq).toBe("6");
    expect(below.nextBeforeSeq).toBe("6");
  });

  it("marks rows read before a change notice stale, and fresh once read again", () => {
    const window = markConversationChanged(replaceConversationWindow(page(rows(20, 1), null), 1), 2);
    expect(conversationRowsStale(window, 10, 2, 2)).toBe(true);
    const fresh = mergeConversationAround(window, around(rows(14, 6), "6", true), 3);
    expect(conversationRowsStale(fresh, 10, 2, 2)).toBe(false);
    expect(conversationRowsStale(fresh, 0, 1, 1)).toBe(true);
  });
});

describe("a later read wins (audit FE-01, DMs)", () => {
  /** Rows `from` down to `to`, newest first. */
  const rows = (from: number, to: number) =>
    Array.from({ length: from - to + 1 }, (_, index) => message(from - index));

  it("a slow newest page never puts an older copy over a page around a DM read since", () => {
    // The tail holds 20..1, read at 1. A newest page starts at 3 and is slow; meanwhile a page
    // around DM 16, read from 5, finds 18 edited and 17 deleted.
    const window = replaceConversationWindow(page(rows(20, 1), null), 1);
    const edited = { ...message(18), text: "edited", editedAtMs: 30 };
    const around = { ...page([...rows(22, 19), edited, ...rows(16, 12)], "12"), hasNewer: true };
    const fresh = mergeConversationAround(window, around, 5);
    expect(fresh.messages.find((row) => row.archiveSeq === "18")).toBe(edited);
    expect(fresh.messages.some((row) => row.archiveSeq === "17")).toBe(false);

    // The slow newest page lands: 21 is new, it still holds the old 18 and the deleted 17.
    const slow = refreshConversationTail(fresh, page([message(21), ...rows(20, 11)], "11"), 3);

    expect(slow.messages.find((row) => row.archiveSeq === "18")).toBe(edited);
    expect(slow.messages.some((row) => row.archiveSeq === "17")).toBe(false);
    expect(slow.messages.map((row) => Number(row.archiveSeq))).toEqual(
      [21, 20, 19, 18, 16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1],
    );
    expect(slow.readAt?.get("delivery-18")).toBe(5);
    expect(slow.readAt?.get("delivery-11")).toBe(3);
  });

  it("a later newest page still replaces what an earlier read returned", () => {
    const window = replaceConversationWindow(page(rows(20, 1), null), 1);
    const around = { ...page(rows(20, 12), "12"), hasNewer: false };
    const read = mergeConversationAround(window, around, 2);
    const edited = { ...message(19), text: "edited later" };
    const later = refreshConversationTail(read, page([message(20), edited, ...rows(18, 11)], "11"), 4);
    expect(later.messages.find((row) => row.archiveSeq === "19")).toBe(edited);
  });
});

describe("the conversation window's byte bound", () => {
  it("keeps long DMs under the byte bound, a page at least, at either end", () => {
    const long = (sequence: number) => ({ ...message(sequence), text: "x".repeat(16_000) });
    const bound = CONVERSATION_MAX_RETAINED_BYTES;
    // Twice what the bound holds, whatever the bound is, so the bound is what trims it.
    const count = Math.max(200, 2 * Math.ceil(bound / retainedConversationBytes([long(1)])));
    const tail = replaceConversationWindow(
      page(Array.from({ length: count }, (_, index) => long(count - index)), "1"),
    );
    expect(retainedConversationBytes(tail.messages)).toBeLessThanOrEqual(bound);
    expect(tail.messages.length).toBeGreaterThanOrEqual(CONVERSATION_MIN_RETAINED_MESSAGES);
    expect(tail.messages[0]?.archiveSeq).toBe(String(count));
    // The cursor left is the one below the new oldest row.
    expect(tail.nextBeforeSeq).toBe(tail.messages.at(-1)?.pageCursor);
    let older = tail;
    for (let index = 0; index < 3; index += 1) {
      const from = Number(older.messages.at(-1)?.archiveSeq) - 1;
      older = appendConversationOlder(
        older,
        page(Array.from({ length: 50 }, (_, offset) => long(from - offset)), String(from - 49)),
      );
    }
    expect(retainedConversationBytes(older.messages)).toBeLessThanOrEqual(bound);
    expect(older.mode).toBe("archive");
  });
});

function page(
  messages: ConversationMessageSnapshot[],
  nextBeforeSeq: string | null,
): ConversationPageResponse {
  return {
    revision: 1,
    messages,
    nextBeforeSeq,
    readThroughSeq: null, readThroughCreatedAtMs: null,
  };
}

function message(sequence: number): ConversationMessageSnapshot {
  return {
    direction: sequence % 2 === 0 ? "incoming" : "outgoing",
    peerAccountId: "peer",
    deliveryId: `delivery-${sequence}`,
    packetId: `packet-${sequence}`,
    createdAtMs: sequence,
    admittedAtMs: sequence,
    archiveSeq: String(sequence),
    pageCursor: String(sequence),
    text: `message-${sequence}`,
    replyTo: null,
    attachments: [],
  };
}
