import { describe, expect, it } from "vitest";
import { parseConversationPage } from "./conversationDto";

const message = (extra: Record<string, unknown> = {}) => ({
  direction: "incoming",
  peerAccountId: "a".repeat(64),
  deliveryId: "b".repeat(32),
  packetId: "c".repeat(64),
  createdAtMs: 1,
  admittedAtMs: 2,
  archiveSeq: "1",
  pageCursor: "1",
  text: "hi",
  editedAtMs: null,
  unreadable: false,
  replyTo: null,
  attachments: [],
  gif: null,
  reactions: [],
  ...extra,
});
const page = (messages: unknown[]) => ({
  revision: 1, locked: false, messages, nextBeforeSeq: null,
  readThroughSeq: null, readThroughCreatedAtMs: null,
});

describe("conversation page parsing (#142)", () => {
  it("reads an unpinned message, which the host sends without the pin keys", () => {
    const [parsed] = parseConversationPage(page([message()])).messages;
    expect(parsed.pinned).toBe(false);
  });

  it("reads the pin keys when the host sends them", () => {
    const [parsed] = parseConversationPage(
      page([message({ pinned: true, pinnedAtMs: 5, pinnedByMe: true, mentionsMe: false })]),
    ).messages;
    expect(parsed.pinned).toBe(true);
  });

  it("still refuses an unknown key", () => {
    expect(() => parseConversationPage(page([message({ surprise: 1 })]))).toThrow();
  });
});

describe("GIF DM parsing", () => {
  const gif = {
    id: "abc123",
    title: "A waving crab",
    animatedUrl: "https://media.giphy.com/media/abc123/giphy.gif",
    stillUrl: "https://media.giphy.com/media/abc123/giphy_s.gif",
    width: 480,
    height: 270,
  };

  it("reads a GIF reference and a localized reply expression", () => {
    const [parsed] = parseConversationPage(page([message({
      text: "",
      gif,
      replyTo: {
        deliveryId: "d".repeat(32),
        state: "available",
        authorAccountId: "e".repeat(64),
        excerpt: "",
        mentionsReader: false,
        expression: "gif",
      },
    })])).messages;
    expect(parsed.gif?.id).toBe("abc123");
    expect(parsed.replyTo?.expression).toBe("gif");
  });

  it("reads the invalid-GIF mark without an image", () => {
    const [parsed] = parseConversationPage(page([message({ gif: null, gifInvalid: true })]))
      .messages;
    expect(parsed.gif).toBeNull();
    expect(parsed.gifInvalid).toBe(true);
  });

  it("refuses a GIF with an unknown key", () => {
    expect(() => parseConversationPage(page([message({ gif: { ...gif, surprise: 1 } })])))
      .toThrow();
  });
});

describe("the forwarded label", () => {
  it("reads it when the host sends it, and its absence as not forwarded", () => {
    const [plain, forwarded] = parseConversationPage(page([message(), message({ forwarded: true })])).messages;
    expect(plain.forwarded).toBeUndefined();
    expect(forwarded.forwarded).toBe(true);
  });

  it("refuses a label that is not a boolean", () => {
    expect(() => parseConversationPage(page([message({ forwarded: "yes" })]))).toThrow();
  });
});

describe("the embedded link preview", () => {
  const preview = { url: "https://example.com/a", title: "A page", thumbnail: 0 };

  it("reads it when the host sends it, and its absence as none", () => {
    const [plain, previewed] = parseConversationPage(
      page([message(), message({ linkPreview: preview })]),
    ).messages;
    expect(plain.linkPreview).toBeUndefined();
    expect(previewed.linkPreview).toEqual(preview);
  });

  it("refuses a preview that is not strictly shaped", () => {
    for (const bad of [{ ...preview, url: "ftp://example.com/" }, { ...preview, extra: 1 },
      { ...preview, thumbnail: 300 }, { ...preview, title: "t".repeat(161) }]) {
      expect(() => parseConversationPage(page([message({ linkPreview: bad })]))).toThrow();
    }
  });
});

describe("the AI sent mark", () => {
  it("reads it when the host sends it and refuses a malformed one", () => {
    const mark = { bot: "b".repeat(64), botName: "helper" };
    const [parsed] = parseConversationPage(page([message({ aiSentBy: mark })])).messages;
    expect(parsed.aiSentBy).toEqual(mark);
    expect(parseConversationPage(page([message()])).messages[0].aiSentBy).toBeUndefined();
    expect(() => parseConversationPage(page([message({ aiSentBy: { bot: "x" } })]))).toThrow();
    expect(() => parseConversationPage(page([message({ aiSentBy: "yes" })]))).toThrow();
  });
});
