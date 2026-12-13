import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedCreateChannel,
  scopedCreateSpace,
  scopedDeleteChannel,
  scopedDeleteSpace,
  scopedListSpaces,
  scopedRemoveSyncingSpace,
  scopedRenameSpace,
  scopedRetrySyncingSpace,
  scopedSpaceChannels,
  scopedSpaceMembersPage,
  scopedUpdateChannel,
  type ScopedChannelAccessChoice,
  parseScopedSpaceMemberSearch,
  scopedSearchSpaceMembers,
  scopedSharedSpaces,
} from "./scopedSpacesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const CATEGORY_ID = "3".repeat(64);
const OWNER_ACCOUNT_ID = "4".repeat(64);
const AVATAR_OPERATION_ID = "5".repeat(64);
const MEMBER_ACCOUNT_ID = "6".repeat(64);
const MEMBERSHIP_OPERATION_ID = "7".repeat(64);
const GENESIS_OPERATION_ID = "8".repeat(64);
const ROLE_ID = "b".repeat(64);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedListSpaces", () => {
  const spaceWithAvatar = {
    spaceId: SPACE_ID,
    name: "Design",
    ownerAccountId: OWNER_ACCOUNT_ID,
    isOwner: true,
    isMember: true,
    permissions: [
      "ban",
      "delete_others_messages",
      "invite",
      "join_voice",
      "kick",
      "manage_channels",
      "manage_roles",
      "manage_space",
      "send_message",
      "speak",
      "unban",
      "view_channel",
    ],
    isAdmin: false,
    channelCount: 3,
    avatar: {
      operationId: AVATAR_OPERATION_ID,
      mediaType: "image/png",
      pixelWidth: 256,
      pixelHeight: 256,
      encodedBytes: 4_096,
      available: true,
    },
    archived: false,
    keysNeedUpdate: false,
  };
  const spaceWithoutAvatar = {
    spaceId: "9".repeat(64),
    name: "Empty",
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: ["send_message", "view_channel"],
    isAdmin: false,
    channelCount: 0,
    avatar: null,
    archived: true,
    keysNeedUpdate: true,
  };

  const syncingSpace = {
    spaceId: "7".repeat(64), name: "Sifir1", sinceMs: 1_700_000_000_000, state: "connecting",
    lastAttemptMs: 1_700_000_100_000, knownMembers: 2,
  };

  it("calls the command with no arguments and returns the parsed list", async () => {
    vi.mocked(invoke).mockResolvedValue({
      spaces: [spaceWithAvatar, spaceWithoutAvatar],
      syncing: [syncingSpace, { ...syncingSpace, spaceId: "8".repeat(64), name: null,
        state: "unreachable", lastAttemptMs: null }],
      directoryOverflow: 0,
    });
    const response = await scopedListSpaces();
    expect(invoke).toHaveBeenCalledWith("scoped_list_spaces");
    expect(response.spaces).toEqual([spaceWithAvatar, spaceWithoutAvatar]);
    expect(response.syncing).toEqual([
      syncingSpace,
      { ...syncingSpace, spaceId: "8".repeat(64), name: null, state: "unreachable", lastAttemptMs: null },
    ]);
    expect(response.directoryOverflow).toBe(0);
  });

  it("reads a banner the host sends only when set", async () => {
    const banner = {
      operationId: AVATAR_OPERATION_ID, mediaType: "image/png", pixelWidth: 1600, pixelHeight: 400,
      encodedBytes: 70_000, focalX: 0, focalY: 100, available: true,
    };
    vi.mocked(invoke).mockResolvedValue({
      spaces: [{ ...spaceWithoutAvatar, banner }, spaceWithoutAvatar], syncing: [], directoryOverflow: 0,
    });
    const response = await scopedListSpaces();
    expect(response.spaces[0]?.banner).toEqual(banner);
    expect(response.spaces[1]).not.toHaveProperty("banner");
  });

  it.each([
    ["a null banner", null],
    ["an extra banner key", { operationId: AVATAR_OPERATION_ID, mediaType: "image/png", pixelWidth: 1, pixelHeight: 1,
      encodedBytes: 1, focalX: 1, focalY: 1, available: true, extra: 1 }],
    ["a banner focal point over 100", { operationId: AVATAR_OPERATION_ID, mediaType: "image/png", pixelWidth: 1,
      pixelHeight: 1, encodedBytes: 1, focalX: 1, focalY: 101, available: true }],
  ])("rejects a Space with %s", async (_label, banner) => {
    vi.mocked(invoke).mockResolvedValue({ spaces: [{ ...spaceWithoutAvatar, banner }], syncing: [], directoryOverflow: 0 });
    await expect(scopedListSpaces()).rejects.toThrow();
  });

  it.each([
    ["extra top-level key", { spaces: [], syncing: [], directoryOverflow: 0, extra: true }],
    ["missing syncing", { spaces: [], directoryOverflow: 0 }],
    ["extra syncing key", { spaces: [], syncing: [{ ...syncingSpace, members: 3 }], directoryOverflow: 0 }],
    ["empty syncing name", { spaces: [], syncing: [{ ...syncingSpace, name: "" }], directoryOverflow: 0 }],
    ["missing syncing knownMembers", { spaces: [], syncing: [{ ...syncingSpace, knownMembers: undefined }], directoryOverflow: 0 }],
    ["negative syncing lastAttemptMs", { spaces: [], syncing: [{ ...syncingSpace, lastAttemptMs: -1 }], directoryOverflow: 0 }],
    ["unknown syncing state", { spaces: [], syncing: [{ ...syncingSpace, state: "synced" }], directoryOverflow: 0 }],
    ["bad syncing spaceId", { spaces: [], syncing: [{ ...syncingSpace, spaceId: "short" }], directoryOverflow: 0 }],
    ["negative syncing sinceMs", { spaces: [], syncing: [{ ...syncingSpace, sinceMs: -1 }], directoryOverflow: 0 }],
    ["negative directory overflow", { spaces: [], syncing: [], directoryOverflow: -1 }],
    ["extra space key", { spaces: [{ ...spaceWithoutAvatar, extra: true }], syncing: [], directoryOverflow: 0 }],
    [
      "missing space key",
      {
        spaces: [
          {
            spaceId: spaceWithoutAvatar.spaceId,
            ownerAccountId: null,
            isOwner: false,
            isMember: true,
            channelCount: 0,
            avatar: null,
          },
        ],
        syncing: [],
        directoryOverflow: 0,
      },
    ],
    ["bad spaceId", { spaces: [{ ...spaceWithoutAvatar, spaceId: "short" }], syncing: [], directoryOverflow: 0 }],
    ["extra avatar key", { spaces: [{ ...spaceWithAvatar, avatar: { ...spaceWithAvatar.avatar, extra: 1 } }], syncing: [], directoryOverflow: 0 }],
    ["avatar pixelWidth out of u16 range", { spaces: [{ ...spaceWithAvatar, avatar: { ...spaceWithAvatar.avatar, pixelWidth: 70_000 } }], syncing: [], directoryOverflow: 0 }],
    ["permissions as a raw mask", { spaces: [{ ...spaceWithoutAvatar, permissions: 3 }], syncing: [], directoryOverflow: 0 }],
    ["unknown permission", { spaces: [{ ...spaceWithoutAvatar, permissions: ["administrator"] }], syncing: [], directoryOverflow: 0 }],
    ["unsorted permissions", { spaces: [{ ...spaceWithoutAvatar, permissions: ["view_channel", "send_message"] }], syncing: [], directoryOverflow: 0 }],
    ["non-boolean isAdmin", { spaces: [{ ...spaceWithoutAvatar, isAdmin: "no" }], syncing: [], directoryOverflow: 0 }],
    ["non-boolean archived", { spaces: [{ ...spaceWithoutAvatar, archived: "yes" }], syncing: [], directoryOverflow: 0 }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedListSpaces()).rejects.toThrow();
  });
});

describe("scopedRetrySyncingSpace and scopedRemoveSyncingSpace", () => {
  beforeEach(() => vi.mocked(invoke).mockReset().mockResolvedValue(null));

  it("send the Space id and refuse a bad one before invoking", async () => {
    await scopedRetrySyncingSpace(SPACE_ID);
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "pending" });
    await expect(scopedRemoveSyncingSpace(SPACE_ID)).resolves.toBe("pending");
    expect(invoke).toHaveBeenNthCalledWith(1, "scoped_retry_syncing_space", { spaceId: SPACE_ID });
    expect(invoke).toHaveBeenNthCalledWith(2, "scoped_remove_syncing_space", { spaceId: SPACE_ID });
    await expect(scopedRemoveSyncingSpace("short")).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it.each([
    ["no outcome", {}],
    ["an unknown outcome", { outcome: "gone" }],
    ["an extra key", { outcome: "left", operationId: SPACE_ID }],
  ])("rejects a leave response with %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValueOnce(response);
    await expect(scopedRemoveSyncingSpace(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedCreateSpace", () => {
  const created = {
    spaceId: SPACE_ID,
    genesisOperationId: GENESIS_OPERATION_ID,
    defaultChannelsError: null,
  };

  it("passes the name and returns the parsed ids", async () => {
    vi.mocked(invoke).mockResolvedValue(created);
    const response = await scopedCreateSpace("Design", "approval");
    expect(invoke).toHaveBeenCalledWith("scoped_create_space", { name: "Design", joinPolicy: "approval" });
    expect(response).toEqual({
      spaceId: SPACE_ID,
      genesisOperationId: GENESIS_OPERATION_ID,
      defaultChannelsErrorCode: null,
    });
  });

  it("returns the code of the failure that left the Space without its first channels", async () => {
    vi.mocked(invoke).mockResolvedValue({
      ...created,
      defaultChannelsError: { code: "scoped_internal" },
    });
    const response = await scopedCreateSpace("Design", "approval");
    expect(response.spaceId).toBe(SPACE_ID);
    expect(response.defaultChannelsErrorCode).toBe("scoped_internal");
  });

  it.each([
    ["a malformed genesisOperationId", { ...created, genesisOperationId: "short" }],
    ["a missing defaultChannelsError", { spaceId: SPACE_ID, genesisOperationId: GENESIS_OPERATION_ID }],
    ["an error given as a bare string", { ...created, defaultChannelsError: "scoped_internal" }],
    ["an error with no code", { ...created, defaultChannelsError: {} }],
    ["an error with an empty code", { ...created, defaultChannelsError: { code: "" } }],
    ["an error with an extra key", { ...created, defaultChannelsError: { code: "x", entry: 1 } }],
  ])("rejects a response with %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedCreateSpace("Design", "approval")).rejects.toThrow();
  });
});

describe("scopedSpaceChannels", () => {
  const channel = {
    channelId: CHANNEL_ID,
    name: "general",
    mode: "read_only",
    channelType: "text",
    isPrivate: true,
    unreadCount: 2,
    categoryId: CATEGORY_ID,
    topic: "Plans\nand dates",
    icon: "crossed-swords",
    pinnedCount: 3,
    removedMemberMayRead: false,
  };
  const category = { categoryId: CATEGORY_ID, name: "Topics" };

  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSpaceChannels("not-a-valid-id")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns parsed channels and categories", async () => {
    vi.mocked(invoke).mockResolvedValue({ channels: [channel], categories: [category] });
    const response = await scopedSpaceChannels(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_channels", { spaceId: SPACE_ID });
    expect(response).toEqual({ channels: [channel], categories: [category] });
  });

  it("accepts a channel with no category", async () => {
    vi.mocked(invoke).mockResolvedValue({
      channels: [{ ...channel, categoryId: null }],
      categories: [],
    });
    await expect(scopedSpaceChannels(SPACE_ID)).resolves.toBeTruthy();
  });

  it("accepts a channel with no topic", async () => {
    vi.mocked(invoke).mockResolvedValue({
      channels: [{ ...channel, topic: null, pinnedCount: 0 }],
      categories: [],
    });
    const response = await scopedSpaceChannels(SPACE_ID);
    expect(response.channels[0]).toMatchObject({ topic: null, pinnedCount: 0 });
  });

  it("reads a voice channel's chat channel, which the host sends only when set (#214)", async () => {
    const voice = { ...channel, channelType: "voice", chatChannelId: CATEGORY_ID };
    vi.mocked(invoke).mockResolvedValue({ channels: [voice, channel], categories: [] });
    const response = await scopedSpaceChannels(SPACE_ID);
    expect(response.channels[0]?.chatChannelId).toBe(CATEGORY_ID);
    expect(response.channels[1]).not.toHaveProperty("chatChannelId");
  });

  it("refuses an invalid chat channel id", async () => {
    vi.mocked(invoke).mockResolvedValue({
      channels: [{ ...channel, chatChannelId: "nope" }],
      categories: [],
    });
    await expect(scopedSpaceChannels(SPACE_ID)).rejects.toThrow("chatChannelId");
  });

  describe("channel cover", () => {
    const cover = {
      operationId: AVATAR_OPERATION_ID, mediaType: "image/jpeg", pixelWidth: 1600, pixelHeight: 400,
      encodedBytes: 90_000, focalX: 30, focalY: 70, available: false,
    };

    it("reads a cover the host sends only when set", async () => {
      vi.mocked(invoke).mockResolvedValue({ channels: [{ ...channel, cover }, channel], categories: [] });
      const response = await scopedSpaceChannels(SPACE_ID);
      expect(response.channels[0]?.cover).toEqual(cover);
      expect(response.channels[1]).not.toHaveProperty("cover");
    });

    it.each([
      ["a null cover", null],
      ["an extra key", { ...cover, extra: 1 }],
      ["a missing focal point", { ...cover, focalY: undefined }],
      ["a focal point over 100", { ...cover, focalX: 101 }],
      ["a fractional focal point", { ...cover, focalX: 12.5 }],
      ["a negative focal point", { ...cover, focalY: -1 }],
      ["a width out of u16 range", { ...cover, pixelWidth: 70_000 }],
      ["a bad operation id", { ...cover, operationId: "nope" }],
      ["an empty media type", { ...cover, mediaType: "" }],
      ["a non-boolean available", { ...cover, available: "yes" }],
    ])("refuses %s", async (_label, bad) => {
      vi.mocked(invoke).mockResolvedValue({ channels: [{ ...channel, cover: bad }], categories: [] });
      await expect(scopedSpaceChannels(SPACE_ID)).rejects.toThrow();
    });
  });

  it("accepts a channel with no icon", async () => {
    vi.mocked(invoke).mockResolvedValue({ channels: [{ ...channel, icon: null }], categories: [] });
    const response = await scopedSpaceChannels(SPACE_ID);
    expect(response.channels[0]?.icon).toBeNull();
  });

  it.each([
    ["extra channel key", { channels: [{ ...channel, extra: true }], categories: [] }],
    ["unknown mode", { channels: [{ ...channel, mode: "write_only" }], categories: [] }],
    ["unknown channel type", { channels: [{ ...channel, channelType: "video" }], categories: [] }],
    ["non-boolean isPrivate", { channels: [{ ...channel, isPrivate: "yes" }], categories: [] }],
    ["unread count not an integer", { channels: [{ ...channel, unreadCount: 1.5 }], categories: [] }],
    ["empty topic", { channels: [{ ...channel, topic: "" }], categories: [] }],
    ["non-string topic", { channels: [{ ...channel, topic: 7 }], categories: [] }],
    ["negative pinned count", { channels: [{ ...channel, pinnedCount: -1 }], categories: [] }],
    ["missing pinned count", { channels: [{ ...channel, pinnedCount: undefined }], categories: [] }],
    [
      "missing removed-member flag",
      { channels: [{ ...channel, removedMemberMayRead: undefined }], categories: [] },
    ],
    [
      "non-boolean removed-member flag",
      { channels: [{ ...channel, removedMemberMayRead: "yes" }], categories: [] },
    ],
    ["missing icon", { channels: [{ ...channel, icon: undefined }], categories: [] }],
    ["icon not kebab-case", { channels: [{ ...channel, icon: "Crossed_Swords" }], categories: [] }],
    ["empty icon", { channels: [{ ...channel, icon: "" }], categories: [] }],
    ["icon over its bound", { channels: [{ ...channel, icon: "i".repeat(49) }], categories: [] }],
    ["extra category key", { channels: [], categories: [{ ...category, extra: true }] }],
    ["missing top-level key", { channels: [] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceChannels(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedCreateChannel", () => {
  const member = {
    kind: "member" as const,
    accountId: MEMBER_ACCOUNT_ID,
    membershipOperationId: MEMBERSHIP_OPERATION_ID,
  };
  const role = { kind: "role" as const, roleId: ROLE_ID };

  it("pre-validates spaceId and passes name and an open channel's access through", async () => {
    await expect(scopedCreateChannel("bad", "general", { kind: "open" }, "text")).rejects.toThrow(
      "spaceId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();

    vi.mocked(invoke).mockResolvedValue({ channelId: CHANNEL_ID });
    const response = await scopedCreateChannel(SPACE_ID, "general", { kind: "open" }, "text");
    expect(invoke).toHaveBeenCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "general",
      access: { kind: "open" },
      channelType: "text",
      icon: null,
    });
    expect(response).toEqual({ channelId: CHANNEL_ID });
  });

  it("sends a chosen icon and refuses a malformed one before invoking", async () => {
    vi.mocked(invoke).mockResolvedValue({ channelId: CHANNEL_ID });
    await scopedCreateChannel(SPACE_ID, "general", { kind: "open" }, "text", "crossed-swords");
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "general",
      access: { kind: "open" },
      channelType: "text",
      icon: "crossed-swords",
    });
    vi.mocked(invoke).mockClear();
    for (const icon of ["Crown", "-crown", "crown-", "cr--own", "", "i".repeat(49)]) {
      await expect(
        scopedCreateChannel(SPACE_ID, "general", { kind: "open" }, "voice", icon),
      ).rejects.toThrow("icon is invalid");
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("sends a private channel's grantees and an announcement channel's writers", async () => {
    vi.mocked(invoke).mockResolvedValue({ channelId: CHANNEL_ID });
    await scopedCreateChannel(
      SPACE_ID,
      "staff",
      { kind: "private", grantees: [member, role] },
      "text",
    );
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "staff",
      access: { kind: "private", grantees: [member, role] },
      channelType: "text",
      icon: null,
    });
    await scopedCreateChannel(SPACE_ID, "news", { kind: "announcement", writers: [role] }, "text");
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "news",
      access: { kind: "announcement", writers: [role] },
      channelType: "text",
      icon: null,
    });
  });

  it("sends a voice channel's type and refuses an unknown one before invoking", async () => {
    vi.mocked(invoke).mockResolvedValue({ channelId: CHANNEL_ID });
    await scopedCreateChannel(SPACE_ID, "lounge", { kind: "open" }, "voice");
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "lounge",
      access: { kind: "open" },
      channelType: "voice",
      icon: null,
    });
    vi.mocked(invoke).mockClear();
    await expect(
      scopedCreateChannel(SPACE_ID, "bad", { kind: "open" }, "video" as unknown as "voice"),
    ).rejects.toThrow("channelType is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ["everyone as a private grantee", { kind: "private", grantees: [{ kind: "everyone" }] }],
    ["everyone as an announcement writer", { kind: "announcement", writers: [{ kind: "everyone" }] }],
    ["a member grantee with a bad account id", { kind: "private", grantees: [{ ...member, accountId: "short" }] }],
    ["a role grantee with an extra key", { kind: "private", grantees: [{ ...role, mode: "read_only" }] }],
    ["an unknown access kind", { kind: "secret" }],
  ])("refuses %s before invoking", async (_label, access) => {
    await expect(
      scopedCreateChannel(SPACE_ID, "bad", access as unknown as ScopedChannelAccessChoice, "text"),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedUpdateChannel", () => {
  const OPERATION_ID = "9".repeat(64);

  it("sends only the fields to change, an empty icon clearing it", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedUpdateChannel(SPACE_ID, CHANNEL_ID, { icon: "crown" });
    expect(invoke).toHaveBeenLastCalledWith("scoped_update_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      name: undefined,
      topic: undefined,
      icon: "crown",
    });
    await scopedUpdateChannel(SPACE_ID, CHANNEL_ID, { icon: null });
    expect(invoke).toHaveBeenLastCalledWith("scoped_update_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      name: undefined,
      topic: undefined,
      icon: "",
    });
    const response = await scopedUpdateChannel(SPACE_ID, CHANNEL_ID, { name: "plans", topic: "" });
    expect(invoke).toHaveBeenLastCalledWith("scoped_update_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      name: "plans",
      topic: "",
      icon: undefined,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it.each([
    ["a bad space id", "short", CHANNEL_ID, { icon: "crown" }, "spaceId is invalid"],
    ["a bad channel id", SPACE_ID, "short", { icon: "crown" }, "channelId is invalid"],
    ["nothing to change", SPACE_ID, CHANNEL_ID, {}, "update is invalid"],
    ["an empty name", SPACE_ID, CHANNEL_ID, { name: "" }, "name is invalid"],
    ["an icon not kebab-case", SPACE_ID, CHANNEL_ID, { icon: "Crown" }, "icon is invalid"],
    ["an empty icon id", SPACE_ID, CHANNEL_ID, { icon: "" }, "icon is invalid"],
  ])("refuses %s before invoking", async (_label, spaceId, channelId, update, message) => {
    await expect(scopedUpdateChannel(spaceId, channelId, update)).rejects.toThrow(message);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedDeleteChannel", () => {
  const OPERATION_ID = "9".repeat(64);

  it("sends the two ids and returns the deletion's operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedDeleteChannel(SPACE_ID, CHANNEL_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_delete_channel", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it.each([
    ["a bad space id", "short", CHANNEL_ID, "spaceId is invalid"],
    ["a bad channel id", SPACE_ID, "short", "channelId is invalid"],
  ])("refuses %s before invoking", async (_label, spaceId, channelId, message) => {
    await expect(scopedDeleteChannel(spaceId, channelId)).rejects.toThrow(message);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("refuses a reply that is not an operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: "short" });
    await expect(scopedDeleteChannel(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});

describe("scopedRenameSpace", () => {
  const OPERATION_ID = "9".repeat(64);

  it("sends the new name and returns the rename's operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedRenameSpace(SPACE_ID, "Design Crew");
    expect(invoke).toHaveBeenLastCalledWith("scoped_rename_space", {
      spaceId: SPACE_ID,
      name: "Design Crew",
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it.each([
    ["a bad space id", "short", "Design", "spaceId is invalid"],
    ["an empty name", SPACE_ID, "", "name is invalid"],
  ])("refuses %s before invoking", async (_label, spaceId, name, message) => {
    await expect(scopedRenameSpace(spaceId, name)).rejects.toThrow(message);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedDeleteSpace", () => {
  const OPERATION_ID = "9".repeat(64);

  it("sends the Space id and returns the deletion's operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedDeleteSpace(SPACE_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_delete_space", { spaceId: SPACE_ID });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("refuses a bad Space id before invoking", async () => {
    await expect(scopedDeleteSpace("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedSpaceMembersPage", () => {
  const member = {
    accountId: MEMBER_ACCOUNT_ID,
    isOwner: true,
    isLocal: true,
    displayName: null,
    membershipOperationId: MEMBERSHIP_OPERATION_ID,
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
  };

  it("pre-validates spaceId and returns parsed members", async () => {
    await expect(scopedSpaceMembersPage("bad", null, 500)).rejects.toThrow("spaceId is invalid");

    vi.mocked(invoke).mockResolvedValue({ members: [member], next: null, total: 1, bots: 0 });
    const response = await scopedSpaceMembersPage(SPACE_ID, null, 500);
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_members_page", { spaceId: SPACE_ID, limit: 500 });
    expect(response).toEqual({ members: [member], next: null, total: 1, bots: 0 });
  });

  it("returns a member's display name", async () => {
    const named = { ...member, displayName: "Ada" };
    vi.mocked(invoke).mockResolvedValue({ members: [named], next: null, total: 1, bots: 0 });
    await expect(scopedSpaceMembersPage(SPACE_ID, null, 500)).resolves.toEqual({ members: [named], next: null, total: 1, bots: 0 });
  });

  it("returns a bot's AI-operated flag (docs/design/bot-mcp.md 5.8)", async () => {
    const operated = { ...member, isLocal: false, automated: true, aiOperated: true };
    const plain = { ...member, aiOperated: false };
    vi.mocked(invoke).mockResolvedValue({ members: [operated, plain], next: null, total: 2, bots: 1 });
    const response = await scopedSpaceMembersPage(SPACE_ID, null, 500);
    expect(response.members.map((entry) => entry.aiOperated === true)).toEqual([true, false]);
  });

  it("returns an Admin's flag and every role a member holds", async () => {
    const admin = { ...member, isOwner: false, isLocal: false, isAdmin: true, roleIds: [ROLE_ID] };
    vi.mocked(invoke).mockResolvedValue({ members: [admin], next: null, total: 1, bots: 0 });
    await expect(scopedSpaceMembersPage(SPACE_ID, null, 500)).resolves.toEqual({ members: [admin], next: null, total: 1, bots: 0 });
  });

  it("returns a member's photo mark: whether its card has a photo, and the card's revision", async () => {
    const withPhoto = { ...member, hasAvatar: true, photoHash: null, profileRevision: 7 };
    const named = { ...member, hasAvatar: false, photoHash: null, profileRevision: 3 };
    vi.mocked(invoke).mockResolvedValue({ members: [withPhoto, named, member], next: null, total: 1, bots: 0 });
    const response = await scopedSpaceMembersPage(SPACE_ID, null, 500);
    expect(response.members.map((entry) => [entry.hasAvatar, entry.profileRevision])).toEqual([
      [true, 7],
      [false, 3],
      [false, null],
    ]);
  });

  it.each([
    ["extra member key", { members: [{ ...member, extra: true }], next: null, total: 1, bots: 0 }],
    ["missing hasAvatar", { members: [{ ...member, hasAvatar: undefined, photoHash: null }], next: null, total: 1, bots: 0 }],
    ["missing profileRevision", { members: [{ ...member, profileRevision: undefined }], next: null, total: 1, bots: 0 }],
    ["non-boolean hasAvatar", { members: [{ ...member, hasAvatar: 1, photoHash: null }], next: null, total: 1, bots: 0 }],
    ["non-numeric profileRevision", { members: [{ ...member, profileRevision: "7" }], next: null, total: 1, bots: 0 }],
    ["negative profileRevision", { members: [{ ...member, profileRevision: -1 }], next: null, total: 1, bots: 0 }],
    ["fractional profileRevision", { members: [{ ...member, profileRevision: 1.5 }], next: null, total: 1, bots: 0 }],
    ["undefined displayName", { members: [{ ...member, displayName: undefined }], next: null, total: 1, bots: 0 }],
    ["non-string displayName", { members: [{ ...member, displayName: 1 }], next: null, total: 1, bots: 0 }],
    ["bad membershipOperationId", { members: [{ ...member, membershipOperationId: "short" }], next: null, total: 1, bots: 0 }],
    ["non-boolean isOwner", { members: [{ ...member, isOwner: 1 }], next: null, total: 1, bots: 0 }],
    ["non-boolean isAdmin", { members: [{ ...member, isAdmin: null }], next: null, total: 1, bots: 0 }],
    ["roleIds not an array", { members: [{ ...member, roleIds: ROLE_ID }], next: null, total: 1, bots: 0 }],
    ["bad role id", { members: [{ ...member, roleIds: ["B".repeat(64)] }], next: null, total: 1, bots: 0 }],
    ["missing automated", { members: [{ ...member, automated: undefined }], next: null, total: 1, bots: 0 }],
    ["non-boolean automated", { members: [{ ...member, automated: 1 }], next: null, total: 1, bots: 0 }],
    ["non-boolean aiOperated", { members: [{ ...member, aiOperated: "yes" }], next: null, total: 1, bots: 0 }],
    ["missing bots", { members: [member], next: null, total: 1 }],
    ["negative bots", { members: [member], next: null, total: 1, bots: -1 }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceMembersPage(SPACE_ID, null, 500)).rejects.toThrow();
  });
});

describe("scopedSearchSpaceMembers (#52)", () => {
  it("asks for one page of a search and reads its cursor, refusing a malformed one", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ members: [], next: "ab12" });
    await expect(scopedSearchSpaceMembers("a".repeat(64), "kenji", null, 25)).resolves.toEqual({ members: [], next: "ab12" });
    expect(invoke).toHaveBeenLastCalledWith("scoped_search_space_members", { spaceId: "a".repeat(64), query: "kenji", after: null, limit: 25 });
    expect(() => parseScopedSpaceMemberSearch({ members: [], next: "not hex" })).toThrow();
    await expect(scopedSearchSpaceMembers("a".repeat(64), "x", null, 51)).rejects.toThrow();
  });
});

describe("scopedSharedSpaces", () => {
  it("asks once for the batch and reads each account's Spaces in the order asked", async () => {
    vi.mocked(invoke).mockResolvedValue({
      accounts: [
        { accountId: MEMBER_ACCOUNT_ID, spaceIds: [SPACE_ID] },
        { accountId: OWNER_ACCOUNT_ID, spaceIds: [] },
      ],
    });
    const shared = await scopedSharedSpaces([MEMBER_ACCOUNT_ID, OWNER_ACCOUNT_ID]);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("scoped_shared_spaces", { accountIds: [MEMBER_ACCOUNT_ID, OWNER_ACCOUNT_ID] });
    expect([...shared]).toEqual([
      [MEMBER_ACCOUNT_ID, [SPACE_ID]],
      [OWNER_ACCOUNT_ID, []],
    ]);
  });

  it("refuses an answer about other accounts, a missing one or a malformed Space id", async () => {
    vi.mocked(invoke).mockResolvedValue({ accounts: [{ accountId: OWNER_ACCOUNT_ID, spaceIds: [] }] });
    await expect(scopedSharedSpaces([MEMBER_ACCOUNT_ID])).rejects.toThrow("accountId is invalid");
    vi.mocked(invoke).mockResolvedValue({ accounts: [] });
    await expect(scopedSharedSpaces([MEMBER_ACCOUNT_ID])).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ accounts: [{ accountId: MEMBER_ACCOUNT_ID, spaceIds: ["nope"] }] });
    await expect(scopedSharedSpaces([MEMBER_ACCOUNT_ID])).rejects.toThrow("spaceId is invalid");
  });
});
