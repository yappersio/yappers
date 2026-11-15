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
