import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelMessages,
  scopedDeleteMessage,
  scopedEditMessage,
  scopedMarkChannelRead,
} from "../../bridge/scopedMessagesBridge";
import {
  scopedCreateChannel,
  scopedCreateSpace,
  scopedListSpaces,
  scopedSpaceChannels,
} from "../../bridge/scopedSpacesBridge";

import {
  createScopedChannelAction,
  createScopedSpaceAction,
  deleteScopedMessageAction,
  editScopedMessageAction,
  markScopedChannelReadIfNewest,
} from "./scopedSpaceActions";
import { scopedChannelMessagesKey, scopedChannelsKey, SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore, type ScopedChannelMessagesEntry } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedSendMessage: vi.fn(),
  scopedEditMessage: vi.fn(),
  scopedDeleteMessage: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));

vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const OPERATION_ID = "c".repeat(64);

function message(byte: string) {
  return {
    messageId: byte.repeat(64),
    createOperationId: byte.repeat(64),
    authorAccountId: byte.repeat(64),
    authorDeviceId: byte.repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "deleted" as const },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

beforeEach(() => {
  vi.mocked(scopedChannelMessages).mockReset();
  vi.mocked(scopedEditMessage).mockReset();
  vi.mocked(scopedDeleteMessage).mockReset();
  vi.mocked(scopedMarkChannelRead).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedCreateSpace).mockReset();
  vi.mocked(scopedCreateChannel).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset();
});

describe("editScopedMessageAction", () => {
  it("calls the bridge with the exact createOperationId being edited", async () => {
    vi.mocked(scopedEditMessage).mockResolvedValue({
      messageId: "m".repeat(64),
      operationId: "o".repeat(64),
    });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [], nextCursor: null });
    const store = createScopedSpaceQueryStore();

    const result = await editScopedMessageAction(
      store,
      SPACE_ID,
      CHANNEL_ID,
      OPERATION_ID,
      "edited text",
    );

    expect(result).toEqual({ ok: true });
    expect(scopedEditMessage).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      OPERATION_ID,
      "edited text",
      [],
    );
  });
});

describe("deleteScopedMessageAction", () => {
  it("calls the bridge with the right createOperationId and only removes the message once refetched", async () => {
    vi.mocked(scopedDeleteMessage).mockResolvedValue({ operationId: "o".repeat(64) });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [], nextCursor: null });
    const store = createScopedSpaceQueryStore();
    const key = scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID);
    store.getState().replace(key, {
      kind: "messages",
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      status: "ready",
      messages: [message("d")],
      nextCursor: null,
      requestGeneration: 1,
      errorCode: null,
    });

    const pending = deleteScopedMessageAction(store, SPACE_ID, CHANNEL_ID, OPERATION_ID);
    // Still showing the message: the delete has not been confirmed yet.
    const beforeEntry = store.getState().entries[key] as ScopedChannelMessagesEntry;
    expect(beforeEntry.messages).toHaveLength(1);

    const result = await pending;

    expect(result).toEqual({ ok: true });
    expect(scopedDeleteMessage).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, OPERATION_ID);
    const afterEntry = store.getState().entries[key] as ScopedChannelMessagesEntry;
    expect(afterEntry.messages).toHaveLength(0);
  });
});

describe("markScopedChannelReadIfNewest", () => {
  it("marks the newest message once and skips a repeat call for the same operation id", async () => {
    vi.mocked(scopedMarkChannelRead).mockResolvedValue({ spaceId: SPACE_ID, channelId: CHANNEL_ID });
    const store = createScopedSpaceQueryStore();

    const first = await markScopedChannelReadIfNewest(
      store,
      SPACE_ID,
      CHANNEL_ID,
      OPERATION_ID,
      null,
    );
    expect(first).toBe(OPERATION_ID);
    expect(scopedMarkChannelRead).toHaveBeenCalledTimes(1);

    const second = await markScopedChannelReadIfNewest(
      store,
      SPACE_ID,
      CHANNEL_ID,
      OPERATION_ID,
      first,
    );
    expect(second).toBe(OPERATION_ID);
    expect(scopedMarkChannelRead).toHaveBeenCalledTimes(1);
  });

  it("does nothing when there is no newest message to mark yet", async () => {
    const store = createScopedSpaceQueryStore();
    const result = await markScopedChannelReadIfNewest(store, SPACE_ID, CHANNEL_ID, null, null);
    expect(result).toBeNull();
    expect(scopedMarkChannelRead).not.toHaveBeenCalled();
  });
});

describe("createScopedSpaceAction", () => {
  it("creates the Space then refreshes the Space list", async () => {
    vi.mocked(scopedCreateSpace).mockResolvedValue({
      spaceId: SPACE_ID,
      genesisOperationId: "g".repeat(64),
      defaultChannelsErrorCode: null,
    });
    vi.mocked(scopedListSpaces).mockResolvedValue({
      spaces: [
        {
          spaceId: SPACE_ID,
          name: "New Space",
          ownerAccountId: "o".repeat(64),
          isOwner: true,
          isMember: true,
          permissions: ["manage_roles", "send_message", "view_channel"],
          isAdmin: false,
          channelCount: 0,
          avatar: null,
          archived: false,
          keysNeedUpdate: false,
        },
      ],
      syncing: [],
    });
    const store = createScopedSpaceQueryStore();

    const result = await createScopedSpaceAction(store, "New Space", "approval");

    expect(result).toEqual({ ok: true, spaceId: SPACE_ID, defaultChannelsErrorCode: null });
    expect(scopedCreateSpace).toHaveBeenCalledWith("New Space", "approval");
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    const entry = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(entry?.kind === "spaceList" ? entry.spaces[0]?.spaceId : null).toBe(SPACE_ID);
  });

  it("hands on why the new Space lacks its first channels, and still refreshes the list", async () => {
    vi.mocked(scopedCreateSpace).mockResolvedValue({
      spaceId: SPACE_ID,
      genesisOperationId: "g".repeat(64),
      defaultChannelsErrorCode: "scoped_internal",
    });
    vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });

    const result = await createScopedSpaceAction(createScopedSpaceQueryStore(), "New Space", "approval");

    expect(result).toEqual({
      ok: true,
      spaceId: SPACE_ID,
      defaultChannelsErrorCode: "scoped_internal",
    });
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
  });
});

describe("createScopedChannelAction", () => {
  it("creates the channel then refreshes that Space's channels", async () => {
    vi.mocked(scopedCreateChannel).mockResolvedValue({ channelId: CHANNEL_ID });
    vi.mocked(scopedSpaceChannels).mockResolvedValue({
      channels: [
        {
          channelId: CHANNEL_ID,
          name: "general",
          mode: "read_write",
          channelType: "voice",
          isPrivate: false,
          unreadCount: 0,
          categoryId: null,
          topic: null,
          icon: null,
          pinnedCount: 0,
          removedMemberMayRead: false,
        },
      ],
      categories: [],
    });
    const store = createScopedSpaceQueryStore();

    const result = await createScopedChannelAction(
      store,
      SPACE_ID,
      "general",
      { kind: "open" },
      "voice",
      null,
    );

    expect(result).toEqual({ ok: true, channelId: CHANNEL_ID });
    expect(scopedCreateChannel).toHaveBeenCalledWith(
      SPACE_ID,
      "general",
      { kind: "open" },
      "voice",
      null,
    );
    const entry = store.getState().entries[scopedChannelsKey(SPACE_ID)];
    expect(entry?.kind === "channels" ? entry.channels[0]?.channelId : null).toBe(CHANNEL_ID);
  });

  it("creates the channel with its icon, and an announcement channel with its writers", async () => {
    vi.mocked(scopedCreateChannel).mockResolvedValue({ channelId: CHANNEL_ID });
    vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [], categories: [] });
    const writers = [{ kind: "role" as const, roleId: "5".repeat(64) }];

    await createScopedChannelAction(
      createScopedSpaceQueryStore(),
      SPACE_ID,
      "news",
      { kind: "announcement", writers },
      "text",
      "scroll",
    );

    expect(scopedCreateChannel).toHaveBeenLastCalledWith(
      SPACE_ID,
      "news",
      { kind: "announcement", writers },
      "text",
      "scroll",
    );
  });
});
