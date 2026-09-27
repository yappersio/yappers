import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedCreateChannel,
  scopedCreateSpace,
  scopedListSpaces,
  scopedSpaceChannels,
  scopedSpaceMembers,
  type ScopedChannelAccessChoice,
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
  };

  const syncingSpace = { spaceId: "7".repeat(64), sinceMs: 1_700_000_000_000, state: "connecting" };

  it("calls the command with no arguments and returns the parsed list", async () => {
    vi.mocked(invoke).mockResolvedValue({
      spaces: [spaceWithAvatar, spaceWithoutAvatar],
      syncing: [syncingSpace, { ...syncingSpace, spaceId: "8".repeat(64), state: "noPeerReachable" }],
    });
    const response = await scopedListSpaces();
    expect(invoke).toHaveBeenCalledWith("scoped_list_spaces");
    expect(response.spaces).toEqual([spaceWithAvatar, spaceWithoutAvatar]);
    expect(response.syncing).toEqual([
      syncingSpace,
      { ...syncingSpace, spaceId: "8".repeat(64), state: "noPeerReachable" },
    ]);
  });

  it.each([
    ["extra top-level key", { spaces: [], syncing: [], extra: true }],
    ["missing syncing", { spaces: [] }],
    ["extra syncing key", { spaces: [], syncing: [{ ...syncingSpace, name: "Secret" }] }],
    ["unknown syncing state", { spaces: [], syncing: [{ ...syncingSpace, state: "synced" }] }],
    ["bad syncing spaceId", { spaces: [], syncing: [{ ...syncingSpace, spaceId: "short" }] }],
    ["negative syncing sinceMs", { spaces: [], syncing: [{ ...syncingSpace, sinceMs: -1 }] }],
    ["extra space key", { spaces: [{ ...spaceWithoutAvatar, extra: true }], syncing: [] }],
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
      },
    ],
    ["bad spaceId", { spaces: [{ ...spaceWithoutAvatar, spaceId: "short" }], syncing: [] }],
    ["extra avatar key", { spaces: [{ ...spaceWithAvatar, avatar: { ...spaceWithAvatar.avatar, extra: 1 } }], syncing: [] }],
    ["avatar pixelWidth out of u16 range", { spaces: [{ ...spaceWithAvatar, avatar: { ...spaceWithAvatar.avatar, pixelWidth: 70_000 } }], syncing: [] }],
    ["permissions as a raw mask", { spaces: [{ ...spaceWithoutAvatar, permissions: 3 }], syncing: [] }],
    ["unknown permission", { spaces: [{ ...spaceWithoutAvatar, permissions: ["administrator"] }], syncing: [] }],
    ["unsorted permissions", { spaces: [{ ...spaceWithoutAvatar, permissions: ["view_channel", "send_message"] }], syncing: [] }],
    ["non-boolean isAdmin", { spaces: [{ ...spaceWithoutAvatar, isAdmin: "no" }], syncing: [] }],
    ["non-boolean archived", { spaces: [{ ...spaceWithoutAvatar, archived: "yes" }], syncing: [] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedListSpaces()).rejects.toThrow();
  });
});

describe("scopedCreateSpace", () => {
  it("passes the name and returns the parsed ids", async () => {
    vi.mocked(invoke).mockResolvedValue({
      spaceId: SPACE_ID,
      genesisOperationId: GENESIS_OPERATION_ID,
    });
    const response = await scopedCreateSpace("Design");
    expect(invoke).toHaveBeenCalledWith("scoped_create_space", { name: "Design" });
    expect(response).toEqual({ spaceId: SPACE_ID, genesisOperationId: GENESIS_OPERATION_ID });
  });

  it("rejects a response with a malformed genesisOperationId", async () => {
    vi.mocked(invoke).mockResolvedValue({ spaceId: SPACE_ID, genesisOperationId: "short" });
    await expect(scopedCreateSpace("Design")).rejects.toThrow();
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
    pinnedCount: 3,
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
    });
    expect(response).toEqual({ channelId: CHANNEL_ID });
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
    });
    await scopedCreateChannel(SPACE_ID, "news", { kind: "announcement", writers: [role] }, "text");
    expect(invoke).toHaveBeenLastCalledWith("scoped_create_channel", {
      spaceId: SPACE_ID,
      name: "news",
      access: { kind: "announcement", writers: [role] },
      channelType: "text",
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

describe("scopedSpaceMembers", () => {
  const member = {
    accountId: MEMBER_ACCOUNT_ID,
    isOwner: true,
    isLocal: true,
    displayName: null,
    membershipOperationId: MEMBERSHIP_OPERATION_ID,
    isAdmin: false,
    roleIds: [],
  };

  it("pre-validates spaceId and returns parsed members", async () => {
    await expect(scopedSpaceMembers("bad")).rejects.toThrow("spaceId is invalid");

    vi.mocked(invoke).mockResolvedValue({ members: [member] });
    const response = await scopedSpaceMembers(SPACE_ID);
    expect(invoke).toHaveBeenLastCalledWith("scoped_space_members", { spaceId: SPACE_ID });
    expect(response).toEqual({ members: [member] });
  });

  it("returns a member's display name", async () => {
    const named = { ...member, displayName: "Ada" };
    vi.mocked(invoke).mockResolvedValue({ members: [named] });
    await expect(scopedSpaceMembers(SPACE_ID)).resolves.toEqual({ members: [named] });
  });

  it("returns an Admin's flag and every role a member holds", async () => {
    const admin = { ...member, isOwner: false, isLocal: false, isAdmin: true, roleIds: [ROLE_ID] };
    vi.mocked(invoke).mockResolvedValue({ members: [admin] });
    await expect(scopedSpaceMembers(SPACE_ID)).resolves.toEqual({ members: [admin] });
  });

  it.each([
    ["extra member key", { members: [{ ...member, extra: true }] }],
    ["undefined displayName", { members: [{ ...member, displayName: undefined }] }],
    ["non-string displayName", { members: [{ ...member, displayName: 1 }] }],
    ["bad membershipOperationId", { members: [{ ...member, membershipOperationId: "short" }] }],
    ["non-boolean isOwner", { members: [{ ...member, isOwner: 1 }] }],
    ["non-boolean isAdmin", { members: [{ ...member, isAdmin: null }] }],
    ["roleIds not an array", { members: [{ ...member, roleIds: ROLE_ID }] }],
    ["bad role id", { members: [{ ...member, roleIds: ["B".repeat(64)] }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceMembers(SPACE_ID)).rejects.toThrow();
  });
});
