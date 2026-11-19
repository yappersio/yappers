import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelReadMarker,
  scopedChannelMessages,
  scopedChannelMessagesAround,
  scopedDeleteMessage,
  scopedEditMessage,
  scopedMarkChannelRead,
  scopedSendMessage,
} from "./scopedMessagesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const MESSAGE_ID = "4".repeat(64);
const CURSOR = "ab".repeat(20);

const message = {
  messageId: MESSAGE_ID,
  createOperationId: OPERATION_ID,
  authorAccountId: "5".repeat(64),
  authorDeviceId: "6".repeat(64),
  createdAtMs: 1_737_000_000_000,
  edited: false,
  content: { kind: "deleted" as const },
  delivery: null,
  reactions: [],
  pinned: false,
  blockedAuthor: false,
  newcomer: false,
  roleMention: false,
  replyTo: null,
  review: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedChannelMessages", () => {
  it("pre-validates spaceId, channelId, and a non-null before cursor", async () => {
    await expect(scopedChannelMessages("bad", CHANNEL_ID, null, 16)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedChannelMessages(SPACE_ID, "bad", null, 16)).rejects.toThrow(
      "channelId is invalid",
    );
    await expect(scopedChannelMessages(SPACE_ID, CHANNEL_ID, "not-hex", 16)).rejects.toThrow(
      "before is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes before/limit through and returns the parsed page", async () => {
    vi.mocked(invoke).mockResolvedValue({ messages: [message], nextCursor: CURSOR, locked: false });
    const response = await scopedChannelMessages(SPACE_ID, CHANNEL_ID, CURSOR, 16);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_messages", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      before: CURSOR,
      limit: 16,
    });
    expect(response).toEqual({ messages: [message], nextCursor: CURSOR, locked: false });
  });

  it("accepts a null before and a null nextCursor (the last page)", async () => {
    vi.mocked(invoke).mockResolvedValue({ messages: [message], nextCursor: null, locked: false });
    const response = await scopedChannelMessages(SPACE_ID, CHANNEL_ID, null, 16);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_messages", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      before: null,
      limit: 16,
    });
    expect(response.nextCursor).toBeNull();
  });

  it.each([
    ["extra top-level key", { messages: [], nextCursor: null, extra: true }],
    ["malformed nextCursor", { messages: [], nextCursor: "not-hex" }],
    [
      "malformed message in page",
      { messages: [{ ...message, messageId: "short" }], nextCursor: null },
    ],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedChannelMessages(SPACE_ID, CHANNEL_ID, null, 16)).rejects.toThrow();
  });
});

describe("scopedSendMessage/scopedEditMessage/scopedDeleteMessage", () => {
  it("scopedSendMessage passes text through and returns the sent ids", async () => {
    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: OPERATION_ID });
    const response = await scopedSendMessage(SPACE_ID, CHANNEL_ID, "hello");
    expect(invoke).toHaveBeenCalledWith("scoped_send_message", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      text: "hello",
      replyTo: null,
    });
    expect(response).toEqual({ messageId: MESSAGE_ID, operationId: OPERATION_ID });
  });

  it("scopedSendMessage passes a reply target through and pre-validates it", async () => {
    await expect(scopedSendMessage(SPACE_ID, CHANNEL_ID, "hi", "bad")).rejects.toThrow(
      "replyTo is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: OPERATION_ID });
    await scopedSendMessage(SPACE_ID, CHANNEL_ID, "coming", OPERATION_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_send_message", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      text: "coming",
      replyTo: OPERATION_ID,
    });
  });

  it("scopedEditMessage pre-validates createOperationId and passes text through", async () => {
    await expect(scopedEditMessage(SPACE_ID, CHANNEL_ID, "bad-operation-id", "x")).rejects.toThrow(
      "createOperationId is invalid",
    );

    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: OPERATION_ID });
    await scopedEditMessage(SPACE_ID, CHANNEL_ID, OPERATION_ID, "edited");
    expect(invoke).toHaveBeenLastCalledWith("scoped_edit_message", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: OPERATION_ID,
      text: "edited",
    });
  });

  it("scopedDeleteMessage returns the tombstone operation id", async () => {
    const tombstoneId = "7".repeat(64);
    vi.mocked(invoke).mockResolvedValue({ operationId: tombstoneId });
    const response = await scopedDeleteMessage(SPACE_ID, CHANNEL_ID, OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_delete_message", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: OPERATION_ID,
    });
    expect(response).toEqual({ operationId: tombstoneId });
  });

  it("rejects a malformed messageId/operationId in the sent response", async () => {
    vi.mocked(invoke).mockResolvedValue({ messageId: "short", operationId: OPERATION_ID });
    await expect(scopedSendMessage(SPACE_ID, CHANNEL_ID, "hello")).rejects.toThrow();
  });
});

describe("scopedMarkChannelRead", () => {
  it("passes operationId through and echoes the ids back", async () => {
    vi.mocked(invoke).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    const response = await scopedMarkChannelRead(SPACE_ID, CHANNEL_ID, OPERATION_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_mark_channel_read", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      operationId: OPERATION_ID,
    });
    expect(response).toEqual({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
  });

  it("pre-validates operationId before invoking", async () => {
    await expect(scopedMarkChannelRead(SPACE_ID, CHANNEL_ID, "bad")).rejects.toThrow(
      "operationId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedChannelMessagesAround", () => {
  const reply = {
    ...message,
    messageId: "8".repeat(64),
    createOperationId: "9".repeat(64),
    content: { kind: "available" as const, text: "coming", attachments: [], gif: null, gifInvalid: false, sticker: null },
    replyTo: {
      targetOperationId: OPERATION_ID,
      state: "available" as const,
      authorAccountId: "5".repeat(64),
      authorDisplayName: "Ada",
      excerpt: "lunch?",
      hasAttachments: false,
      mentionsReader: true,
      expression: null,
    },
  };

  it("pre-validates the target and passes the page request through", async () => {
    await expect(scopedChannelMessagesAround(SPACE_ID, CHANNEL_ID, "bad", 50)).rejects.toThrow(
      "createOperationId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({
      messages: [reply, message],
      nextCursor: CURSOR,
      hasNewer: true,
      locked: false,
    });
    const response = await scopedChannelMessagesAround(SPACE_ID, CHANNEL_ID, OPERATION_ID, 50);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_messages_around", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: OPERATION_ID,
      limit: 50,
    });
    expect(response).toEqual({ messages: [reply, message], nextCursor: CURSOR, hasNewer: true, locked: false });
  });

  it.each([
    ["a missing hasNewer", { messages: [], nextCursor: null }],
    ["a non-boolean hasNewer", { messages: [], nextCursor: null, hasNewer: "yes" }],
    [
      "a malformed reply",
      {
        messages: [{ ...reply, replyTo: { ...reply.replyTo, state: "gone" } }],
        nextCursor: null,
        hasNewer: false,
      },
    ],
  ])("rejects %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(
      scopedChannelMessagesAround(SPACE_ID, CHANNEL_ID, OPERATION_ID, 50),
    ).rejects.toThrow();
  });
});

it("read marker validation uses the standard typed bridge error", async () => {
  vi.mocked(invoke).mockResolvedValue("invalid");
  await expect(scopedChannelReadMarker(SPACE_ID, CHANNEL_ID)).rejects.toBeInstanceOf(
    BridgeValidationError,
  );
  vi.mocked(invoke).mockResolvedValue("ab".repeat(40));
  await expect(scopedChannelReadMarker(SPACE_ID, CHANNEL_ID)).resolves.toBe("ab".repeat(40));
});
