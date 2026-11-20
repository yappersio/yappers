import { describe, expect, it } from "vitest";

import type { ConversationReplySnapshot } from "../../bridge/backend";
import type { ScopedMessageReply } from "../../bridge/scopedMessageDto";

import { dmReplyFacts, quoteExcerpt, spaceReplyFacts } from "./replyQuoteModel";

const MASK = "\u{2588}\u{2588}\u{2588}";
const ME = "a".repeat(64);
const THEM = "b".repeat(64);

function spaceReply(patch: Partial<ScopedMessageReply> = {}): ScopedMessageReply {
  return {
    targetOperationId: "o".repeat(64),
    state: "available",
    authorAccountId: THEM,
    authorDisplayName: "Mira",
    excerpt: "hello there",
    hasAttachments: false,
    mentionsReader: false,
    ...patch,
  };
}

function dmReply(patch: Partial<ConversationReplySnapshot> = {}): ConversationReplySnapshot {
  return {
    deliveryId: "d".repeat(64),
    state: "available",
    authorAccountId: THEM,
    excerpt: "hello there",
    mentionsReader: false,
    ...patch,
  };
}

describe("the line a quote shows of the message it answers", () => {
  it("is empty for a message with no text", () => {
    expect(quoteExcerpt(null)).toBe("");
    expect(quoteExcerpt("")).toBe("");
    expect(quoteExcerpt("   ")).toBe("");
  });

  it("reads the marks away, as the message reads them", () => {
    expect(quoteExcerpt("**bold** and *italic* and ~~gone~~ and `code`")).toBe(
      "bold and italic and gone and code",
    );
    expect(quoteExcerpt("__under__ [not a link]")).toBe("under [not a link]");
  });

  it("does not tell what a spoiler hides", () => {
    expect(quoteExcerpt("the answer is ||forty-two||")).toBe(`the answer is ${MASK}`);
    expect(quoteExcerpt("||secret||")).not.toContain("secret");
  });

  it("folds white space to single spaces", () => {
    expect(quoteExcerpt("  one \t two\u{a0}\u{a0}three  ")).toBe("one two three");
  });

  it("keeps an address, a mention and a Space link as they were written", () => {
    const text = "see https://example.com/a and @Mira";
    expect(quoteExcerpt(text)).toBe(text);
    expect(quoteExcerpt("join yapinvite1:AAAA_bbbb-cccc")).toBe("join yapinvite1:AAAA_bbbb-cccc");
  });

  it("shows text that only looks like marks as text", () => {
    expect(quoteExcerpt("2 * 3 = 6 and 5 > 4")).toBe("2 * 3 = 6 and 5 > 4");
    expect(quoteExcerpt("\\*not italic\\*")).toBe("*not italic*");
  });
});

describe("the quote of a Space reply", () => {
  const nameOf = (accountId: string) => (accountId === ME ? "You" : "Mira Kaya");

  it("names the author as the channel names its authors, and holds the excerpt and files", () => {
    expect(spaceReplyFacts(spaceReply({ hasAttachments: true }), nameOf)).toEqual({
      state: "available",
      authorAccountId: THEM,
      authorName: "Mira Kaya",
      excerpt: "hello there",
      hasAttachments: true,
      expression: null,
    });
  });

  it("names the reader by their own name", () => {
    expect(spaceReplyFacts(spaceReply({ authorAccountId: ME }), nameOf)).toMatchObject({
      authorAccountId: ME,
      authorName: "You",
    });
  });

  it("falls back to the name the backend held when the author is not known by id", () => {
    expect(
      spaceReplyFacts(spaceReply({ authorAccountId: null, authorDisplayName: "Old name" }), nameOf),
    ).toMatchObject({ authorAccountId: null, authorName: "Old name" });
    expect(
      spaceReplyFacts(spaceReply({ authorAccountId: null, authorDisplayName: null }), nameOf),
    ).toMatchObject({ authorName: "" });
  });

  it("carries a deleted message and a missing one as states only", () => {
    expect(spaceReplyFacts(spaceReply({ state: "deleted" }), nameOf)).toEqual({ state: "deleted" });
    expect(spaceReplyFacts(spaceReply({ state: "missing" }), nameOf)).toEqual({ state: "missing" });
  });

  it("cleans the excerpt of marks and spoilers", () => {
    expect(spaceReplyFacts(spaceReply({ excerpt: "**hi** ||no||" }), nameOf)).toMatchObject({
      excerpt: `hi ${MASK}`,
    });
  });

  it("holds an empty excerpt for a message with files alone", () => {
    expect(
      spaceReplyFacts(spaceReply({ excerpt: "", hasAttachments: true }), nameOf),
    ).toMatchObject({ excerpt: "", hasAttachments: true });
  });
});

describe("the quote of a direct-message reply", () => {
  const names = { accountId: ME, selfName: "Selin", peerName: "Mira" };

  it("names the peer for their message and the reader for their own", () => {
    expect(dmReplyFacts(dmReply(), names)).toEqual({
      state: "available",
      authorAccountId: THEM,
      authorName: "Mira",
      excerpt: "hello there",
      hasAttachments: false,
      expression: null,
    });
    expect(dmReplyFacts(dmReply({ authorAccountId: ME }), names)).toMatchObject({
      authorName: "Selin",
    });
  });

  it("says a message this device does not hold is missing", () => {
    const gone = dmReply({ state: "missing", authorAccountId: null, excerpt: null });
    expect(dmReplyFacts(gone, names)).toEqual({ state: "missing" });
  });

  it("cleans the excerpt", () => {
    expect(dmReplyFacts(dmReply({ excerpt: "||secret|| **ok**" }), names)).toMatchObject({
      excerpt: `${MASK} ok`,
    });
  });
});
