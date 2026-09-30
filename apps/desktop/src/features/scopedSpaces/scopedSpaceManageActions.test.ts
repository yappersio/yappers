import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedDeleteChannel,
  scopedDeleteSpace,
  scopedListSpaces,
  scopedRenameSpace,
  scopedSpaceChannels,
  scopedUpdateChannel,
} from "../../bridge/scopedSpacesBridge";

import {
  deleteScopedChannelAction,
  deleteScopedSpaceAction,
  renameScopedSpaceAction,
  updateScopedChannelAction,
} from "./scopedSpaceManageActions";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelsKey,
  scopedVoiceParticipantsKey,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedRenameSpace: vi.fn(),
  scopedDeleteSpace: vi.fn(),
  scopedUpdateChannel: vi.fn(),
  scopedDeleteChannel: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "c".repeat(64);
const OPERATION = { operationId: "o".repeat(64) };

beforeEach(() => {
  vi.mocked(scopedListSpaces).mockReset().mockResolvedValue({ spaces: [], syncing: [] });
  vi.mocked(scopedSpaceChannels).mockReset().mockResolvedValue({ channels: [], categories: [] });
  vi.mocked(scopedRenameSpace).mockReset();
  vi.mocked(scopedDeleteSpace).mockReset();
  vi.mocked(scopedUpdateChannel).mockReset();
  vi.mocked(scopedDeleteChannel).mockReset();
});

describe("renameScopedSpaceAction", () => {
  it("renames the Space, then refreshes the Space list", async () => {
    vi.mocked(scopedRenameSpace).mockResolvedValue(OPERATION);
    const store = createScopedSpaceQueryStore();

    await expect(renameScopedSpaceAction(store, SPACE_ID, "Design Crew")).resolves.toEqual({ ok: true });

    expect(scopedRenameSpace).toHaveBeenCalledWith(SPACE_ID, "Design Crew");
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]?.kind).toBe("spaceList");
  });

  it("answers the backend's refusal and refreshes nothing", async () => {
    vi.mocked(scopedRenameSpace).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    await expect(renameScopedSpaceAction(store, SPACE_ID, "Design Crew")).resolves.toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });
});

describe("deleteScopedSpaceAction", () => {
  it("deletes the Space, then refreshes the Space list", async () => {
    vi.mocked(scopedDeleteSpace).mockResolvedValue(OPERATION);
    const store = createScopedSpaceQueryStore();

    await expect(deleteScopedSpaceAction(store, SPACE_ID)).resolves.toEqual({ ok: true });

    expect(scopedDeleteSpace).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
  });

  it("counts a Space that is already deleted as done, and still refreshes the list", async () => {
    vi.mocked(scopedDeleteSpace).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    await expect(deleteScopedSpaceAction(store, SPACE_ID)).resolves.toEqual({ ok: true });
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
  });

  it("refuses a caller that is not the owner without refreshing anything", async () => {
    vi.mocked(scopedDeleteSpace).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    await expect(deleteScopedSpaceAction(store, SPACE_ID)).resolves.toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });
});

describe("updateScopedChannelAction", () => {
  it("sends only the change, then refreshes that Space's channels", async () => {
    vi.mocked(scopedUpdateChannel).mockResolvedValue(OPERATION);
    const store = createScopedSpaceQueryStore();

    const result = await updateScopedChannelAction(store, SPACE_ID, CHANNEL_ID, { topic: "Plans" });

    expect(result).toEqual({ ok: true });
    expect(scopedUpdateChannel).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, { topic: "Plans" });
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
  });

  it("answers the backend's refusal", async () => {
    vi.mocked(scopedUpdateChannel).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    await expect(
      updateScopedChannelAction(store, SPACE_ID, CHANNEL_ID, { name: "plans" }),
    ).resolves.toEqual({ ok: false, errorCode: "scoped_not_found" });
    expect(scopedSpaceChannels).not.toHaveBeenCalled();
  });
});

describe("deleteScopedChannelAction", () => {
  function seedChannelEntries(store: ReturnType<typeof createScopedSpaceQueryStore>) {
    const base = { status: "ready", requestGeneration: 1, errorCode: null } as const;
    store.getState().replace(scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID), {
      ...base,
      kind: "messages",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      messages: [],
      nextCursor: null,
    });
    store.getState().replace(scopedChannelAccessKey(SPACE_ID, CHANNEL_ID), {
      ...base,
      kind: "channelAccess",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      grants: [],
    });
    store.getState().replace(scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID), {
      ...base,
      kind: "voiceParticipants",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      participants: [],
    });
  }

  it("deletes the channel, refreshes the list and drops what was cached of it", async () => {
    vi.mocked(scopedDeleteChannel).mockResolvedValue(OPERATION);
    const store = createScopedSpaceQueryStore();
    seedChannelEntries(store);

    await expect(deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID)).resolves.toEqual({ ok: true });

    expect(scopedDeleteChannel).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    const entries = store.getState().entries;
    expect(entries[scopedChannelsKey(SPACE_ID)]?.kind).toBe("channels");
    expect(entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)]).toBeUndefined();
    expect(entries[scopedChannelAccessKey(SPACE_ID, CHANNEL_ID)]).toBeUndefined();
    expect(entries[scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID)]).toBeUndefined();
  });

  it("counts a channel that is already deleted as done", async () => {
    vi.mocked(scopedDeleteChannel).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();
    seedChannelEntries(store);

    await expect(deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID)).resolves.toEqual({ ok: true });
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
    expect(store.getState().entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)]).toBeUndefined();
  });

  it("keeps everything cached when the backend refuses", async () => {
    vi.mocked(scopedDeleteChannel).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();
    seedChannelEntries(store);

    await expect(deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID)).resolves.toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
    expect(scopedSpaceChannels).not.toHaveBeenCalled();
    expect(store.getState().entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)]).toBeDefined();
  });
});
