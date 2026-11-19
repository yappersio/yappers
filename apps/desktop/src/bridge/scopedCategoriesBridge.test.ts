import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedArchiveCategory,
  scopedCreateCategory,
  scopedMoveChannel,
  scopedMoveChannelAndSync,
  scopedRenameCategory,
  scopedSearchMessages,
} from "./scopedCategoriesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const CATEGORY_ID = "3".repeat(64);
const OTHER_CHANNEL_ID = "4".repeat(64);
const OPERATION_ID = "5".repeat(64);
const SEARCH_CURSOR = "cd".repeat(68);

const message = {
  messageId: "6".repeat(64),
  createOperationId: "7".repeat(64),
  authorAccountId: "8".repeat(64),
  authorDeviceId: "9".repeat(64),
  createdAtMs: 1_737_000_000_000,
  edited: false,
  content: { kind: "available" as const, text: "needle", attachments: [], gif: null, gifInvalid: false, sticker: null },
  delivery: null,
  reactions: [],
  pinned: false,
  blockedAuthor: false,
  newcomer: false, roleMention: false,
  replyTo: null,
  review: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedCreateCategory/scopedRenameCategory/scopedArchiveCategory", () => {
  it("scopedCreateCategory passes name through and returns categoryId", async () => {
    vi.mocked(invoke).mockResolvedValue({ categoryId: CATEGORY_ID });
    const response = await scopedCreateCategory(SPACE_ID, "Topics");
    expect(invoke).toHaveBeenCalledWith("scoped_create_category", {
      spaceId: SPACE_ID,
      name: "Topics",
    });
    expect(response).toEqual({ categoryId: CATEGORY_ID });
  });

  it("scopedRenameCategory pre-validates categoryId and returns the operation response", async () => {
    await expect(scopedRenameCategory(SPACE_ID, "bad", "Renamed")).rejects.toThrow(
      "categoryId is invalid",
    );
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedRenameCategory(SPACE_ID, CATEGORY_ID, "Renamed");
    expect(invoke).toHaveBeenLastCalledWith("scoped_rename_category", {
      spaceId: SPACE_ID,
      categoryId: CATEGORY_ID,
      name: "Renamed",
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("scopedArchiveCategory passes categoryId through", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedArchiveCategory(SPACE_ID, CATEGORY_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_archive_category", {
      spaceId: SPACE_ID,
      categoryId: CATEGORY_ID,
    });
  });
});

describe("scopedMoveChannel", () => {
  it("passes null neighbours/category through unchanged", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedMoveChannel(SPACE_ID, CHANNEL_ID, null, null, null);
    expect(invoke).toHaveBeenCalledWith("scoped_move_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      categoryId: null,
      afterChannelId: null,
      beforeChannelId: null,
    });
  });

  it("passes concrete ids through", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedMoveChannel(SPACE_ID, CHANNEL_ID, CATEGORY_ID, OTHER_CHANNEL_ID, null);
    expect(invoke).toHaveBeenCalledWith("scoped_move_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      categoryId: CATEGORY_ID,
      afterChannelId: OTHER_CHANNEL_ID,
      beforeChannelId: null,
    });
  });

  it("scopedMoveChannelAndSync moves and syncs in one command", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID, synced: false });
    await expect(
      scopedMoveChannelAndSync(SPACE_ID, CHANNEL_ID, CATEGORY_ID, OTHER_CHANNEL_ID, null),
    ).resolves.toEqual({ operationId: OPERATION_ID, synced: false });
    expect(invoke).toHaveBeenCalledWith("scoped_move_channel_and_sync", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      categoryId: CATEGORY_ID,
      afterChannelId: OTHER_CHANNEL_ID,
      beforeChannelId: null,
    });
    await expect(scopedMoveChannelAndSync(SPACE_ID, CHANNEL_ID, null as never, null, null)).rejects.toThrow(
      "categoryId is invalid",
    );
  });

  it.each([
    ["a missing synced", { operationId: OPERATION_ID }],
    ["a non-boolean synced", { operationId: OPERATION_ID, synced: 1 }],
    ["an extra key", { operationId: OPERATION_ID, synced: true, extra: 1 }],
  ])("scopedMoveChannelAndSync rejects %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(
      scopedMoveChannelAndSync(SPACE_ID, CHANNEL_ID, CATEGORY_ID, null, null),
    ).rejects.toThrow();
  });

  it("pre-validates a malformed categoryId before invoking", async () => {
    await expect(scopedMoveChannel(SPACE_ID, CHANNEL_ID, "bad", null, null)).rejects.toThrow(
      "categoryId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("pre-validates a malformed afterChannelId before invoking", async () => {
    await expect(scopedMoveChannel(SPACE_ID, CHANNEL_ID, null, "bad", null)).rejects.toThrow(
      "afterChannelId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("pre-validates a malformed beforeChannelId before invoking", async () => {
    await expect(scopedMoveChannel(SPACE_ID, CHANNEL_ID, null, null, "bad")).rejects.toThrow(
      "beforeChannelId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedSearchMessages", () => {
  it("pre-validates a malformed cursor before invoking", async () => {
    await expect(
      scopedSearchMessages(SPACE_ID, CHANNEL_ID, "needle", "not-hex", 10),
    ).rejects.toThrow("cursor is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes query/cursor/limit through and returns parsed results", async () => {
    vi.mocked(invoke).mockResolvedValue({ results: [message], nextCursor: SEARCH_CURSOR });
    const response = await scopedSearchMessages(SPACE_ID, CHANNEL_ID, "needle", null, 10);
    expect(invoke).toHaveBeenCalledWith("scoped_search_messages", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      query: "needle",
      cursor: null,
      limit: 10,
    });
    expect(response).toEqual({ results: [message], nextCursor: SEARCH_CURSOR });
  });

  it("rejects a response with a malformed result", async () => {
    vi.mocked(invoke).mockResolvedValue({
      results: [{ ...message, messageId: "short" }],
      nextCursor: null,
    });
    await expect(
      scopedSearchMessages(SPACE_ID, CHANNEL_ID, "needle", null, 10),
    ).rejects.toThrow();
  });
});
