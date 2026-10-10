import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";

import { REPLY_EXCERPT_CHARS, directReplyOf, isReplyKey, replyExcerpt, scopedReplyOf } from "./replyModel";

const SELF = "a".repeat(64);
const AIKO = "b".repeat(64);

function channelMessage(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: "m".repeat(64),
    createOperationId: "o".repeat(64),
    authorAccountId: AIKO,
    authorDeviceId: "d".repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "available", text: "See you at noon", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

function directMessage(overrides: Partial<ConversationMessageSnapshot> = {}): ConversationMessageSnapshot {
  return {
    direction: "incoming",
    peerAccountId: AIKO,
    deliveryId: "e".repeat(32),
    packetId: "p",
    createdAtMs: 1,
    admittedAtMs: 1,
    archiveSeq: "4",
    text: "Did you see it?",
    replyTo: null,
    attachments: [],
    ...overrides,
  };
}

const NO_MODIFIERS = { ctrlKey: false, altKey: false, metaKey: false, shiftKey: false };

describe("the key that answers a focused row", () => {
  it("is a bare R, in either case", () => {
    expect(isReplyKey({ key: "r", ...NO_MODIFIERS })).toBe(true);
    expect(isReplyKey({ key: "R", ...NO_MODIFIERS })).toBe(true);
  });

  it("is no shortcut of the browser or the app: R with a modifier is left alone", () => {
    for (const modifier of ["ctrlKey", "altKey", "metaKey", "shiftKey"] as const) {
      expect(isReplyKey({ key: "r", ...NO_MODIFIERS, [modifier]: true }), modifier).toBe(false);
    }
  });

  it("is no other key", () => {
    expect(isReplyKey({ key: "e", ...NO_MODIFIERS })).toBe(false);
    expect(isReplyKey({ key: "Enter", ...NO_MODIFIERS })).toBe(false);
  });
});

describe("replyExcerpt", () => {
  it("is the first line that says something, trimmed", () => {
    expect(replyExcerpt("  first line  \nsecond")).toBe("first line");
    expect(replyExcerpt("\n\n   \r\nthe third\nthe fourth")).toBe("the third");
    expect(replyExcerpt("one\rtwo")).toBe("one");
  });

  it("is empty for a message with only files or blank text", () => {
    expect(replyExcerpt(null)).toBe("");
    expect(replyExcerpt("")).toBe("");
    expect(replyExcerpt(" \n \t ")).toBe("");
  });

  it("is cut at 120 characters, counting a surrogate pair as one", () => {
    expect(replyExcerpt("x".repeat(300))).toHaveLength(REPLY_EXCERPT_CHARS);
    const pairs = "\u{1F600}".repeat(REPLY_EXCERPT_CHARS + 5);
    expect([...replyExcerpt(pairs)]).toHaveLength(REPLY_EXCERPT_CHARS);
    // Never half of a pair.
    expect(replyExcerpt(pairs).endsWith("\u{1F600}")).toBe(true);
    expect(replyExcerpt("y".repeat(REPLY_EXCERPT_CHARS))).toHaveLength(REPLY_EXCERPT_CHARS);
  });
});

describe("the reply to a channel message", () => {
  it("names the message by its create operation id, its author and its first line", () => {
    const reply = scopedReplyOf(channelMessage(), SELF, "Aiko");
    expect(reply).toEqual({
      targetId: "o".repeat(64),
      authorAccountId: AIKO,
      authorName: "Aiko",
      own: false,
      excerpt: "See you at noon",
      hasAttachments: false,
    });
  });

  it("is to oneself for the reader's own message, with no name to show", () => {
    const reply = scopedReplyOf(channelMessage({ authorAccountId: SELF }), SELF, "You");
    expect(reply).toMatchObject({ own: true, authorName: "", authorAccountId: SELF });
  });

  it("notes the files of a message, which may have no text", () => {
    const withFiles = channelMessage({
      content: {
        kind: "available",
        text: null,
        attachments: [
          {
            originOperationId: "f".repeat(64),
            fileName: "photo.png",
            mediaType: "image/png",
            ciphertextBytes: 10,
            plaintextBytes: 8,
            state: "available",
          },
        ],
      },
    });
    expect(scopedReplyOf(withFiles, SELF, "Aiko")).toMatchObject({ excerpt: "", hasAttachments: true });
  });

  it("cannot answer a message that is deleted or cannot be read yet", () => {
    for (const kind of ["deleted", "keyPending", "contentPending", "malformed"] as const) {
      expect(scopedReplyOf(channelMessage({ content: { kind } }), SELF, "Aiko")).toBeNull();
    }
  });
});

describe("the reply to a direct message", () => {
  it("names the DM by its delivery id and the friend as its author", () => {
    expect(directReplyOf(directMessage(), SELF, "Aiko")).toEqual({
      targetId: "e".repeat(32),
      authorAccountId: AIKO,
      authorName: "Aiko",
      own: false,
      excerpt: "Did you see it?",
      hasAttachments: false,
    });
  });

  it("is to oneself for an outgoing DM", () => {
    expect(directReplyOf(directMessage({ direction: "outgoing" }), SELF, "Aiko")).toMatchObject({
      own: true,
      authorName: "",
      authorAccountId: SELF,
    });
  });

  it("notes the files a DM carries", () => {
    const file = {
      contentId: "c".repeat(64),
      fileName: "report.pdf",
      mediaType: "application/pdf",
      plaintextBytes: 10,
      state: "available" as const,
      failure: null,
      fetchCancelId: null,
    };
    expect(directReplyOf(directMessage({ text: "", attachments: [file] }), SELF, "Aiko")).toMatchObject({
      excerpt: "",
      hasAttachments: true,
    });
  });
});
