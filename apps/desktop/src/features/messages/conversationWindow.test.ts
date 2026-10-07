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
  CONVERSATION_MAX_RETAINED_MESSAGES,
  refreshConversationTail,
  replaceConversationWindow,
} from "./conversationWindow";

describe("conversation window", () => {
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
        Array.from({ length: 50 }, (_, index) => message(950 - index)),
        "901",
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

function page(
  messages: ConversationMessageSnapshot[],
  nextBeforeSeq: string | null,
): ConversationPageResponse {
  return {
    revision: 1,
    messages,
    nextBeforeSeq,
    readThroughSeq: null,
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
