import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedArchiveCategory,
  scopedCreateCategory,
  scopedMoveChannel,
  scopedRenameCategory,
} from "../../bridge/scopedCategoriesBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";

import {
  archiveScopedCategoryAction,
  createScopedCategoryAction,
  moveScopedChannelAction,
  renameScopedCategoryAction,
} from "./scopedCategoryActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedCategoriesBridge", () => ({
  scopedCreateCategory: vi.fn(),
  scopedRenameCategory: vi.fn(),
  scopedArchiveCategory: vi.fn(),
  scopedMoveChannel: vi.fn(),
  scopedSearchMessages: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CATEGORY_ID = "b".repeat(64);
const CHANNEL_ID = "c".repeat(64);
const AFTER_CHANNEL_ID = "d".repeat(64);

beforeEach(() => {
  vi.mocked(scopedCreateCategory).mockReset();
  vi.mocked(scopedRenameCategory).mockReset();
  vi.mocked(scopedArchiveCategory).mockReset();
  vi.mocked(scopedMoveChannel).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset().mockResolvedValue({ channels: [], categories: [] });
});

describe("createScopedCategoryAction", () => {
  it("creates the category then refreshes that Space's channels", async () => {
    vi.mocked(scopedCreateCategory).mockResolvedValue({ categoryId: CATEGORY_ID });
    const store = createScopedSpaceQueryStore();

    const result = await createScopedCategoryAction(store, SPACE_ID, "General");

    expect(scopedCreateCategory).toHaveBeenCalledWith(SPACE_ID, "General");
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
    expect(result).toEqual({ ok: true, categoryId: CATEGORY_ID });
    const entry = store.getState().entries[scopedChannelsKey(SPACE_ID)];
    expect(entry?.kind).toBe("channels");
  });
});

describe("renameScopedCategoryAction", () => {
  it("calls the bridge with the Space, category id and new name", async () => {
    vi.mocked(scopedRenameCategory).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await renameScopedCategoryAction(store, SPACE_ID, CATEGORY_ID, "Renamed");

    expect(scopedRenameCategory).toHaveBeenCalledWith(SPACE_ID, CATEGORY_ID, "Renamed");
    expect(result).toEqual({ ok: true });
  });
});

describe("archiveScopedCategoryAction", () => {
  it("calls the bridge with the Space and category id", async () => {
    vi.mocked(scopedArchiveCategory).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await archiveScopedCategoryAction(store, SPACE_ID, CATEGORY_ID);

    expect(scopedArchiveCategory).toHaveBeenCalledWith(SPACE_ID, CATEGORY_ID);
    expect(result).toEqual({ ok: true });
  });

  it("surfaces the bridge's own error code", async () => {
    vi.mocked(scopedArchiveCategory).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    const result = await archiveScopedCategoryAction(store, SPACE_ID, CATEGORY_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_found" });
  });
});

describe("moveScopedChannelAction", () => {
  it("calls the bridge with the channel's destination category and computed neighbours", async () => {
    vi.mocked(scopedMoveChannel).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await moveScopedChannelAction(store, SPACE_ID, CHANNEL_ID, CATEGORY_ID, {
      afterChannelId: AFTER_CHANNEL_ID,
      beforeChannelId: null,
    });

    expect(scopedMoveChannel).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      CATEGORY_ID,
      AFTER_CHANNEL_ID,
      null,
    );
    expect(result).toEqual({ ok: true });
  });

  it("moves a channel back to uncategorised with a null category id", async () => {
    vi.mocked(scopedMoveChannel).mockResolvedValue({ operationId: "o".repeat(64) });
    const store = createScopedSpaceQueryStore();

    await moveScopedChannelAction(store, SPACE_ID, CHANNEL_ID, null, {
      afterChannelId: null,
      beforeChannelId: null,
    });

    expect(scopedMoveChannel).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, null, null, null);
  });
});
