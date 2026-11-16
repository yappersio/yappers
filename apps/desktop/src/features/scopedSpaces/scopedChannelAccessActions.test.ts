import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelAccess,
  scopedGrantChannelAccess,
  scopedRevokeChannelAccess,
  type ScopedChannelAccessGrant,
} from "../../bridge/scopedChannelAccessBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";

import {
  grantScopedChannelAccessAction,
  revokeScopedChannelAccessAction,
} from "./scopedChannelAccessActions";
import { scopedChannelAccessKey, scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedChannelAccessBridge", () => ({
  SCOPED_CHANNEL_MODES: ["read_write", "read_only"],
  scopedChannelAccess: vi.fn(),
  scopedGrantChannelAccess: vi.fn(),
  scopedRevokeChannelAccess: vi.fn(),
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

const EVERYONE_GRANT: ScopedChannelAccessGrant = {
  grantId: OPERATION_ID,
  grantee: { kind: "everyone" },
  mode: "read_only",
};
const CHANNEL = {
  channelId: CHANNEL_ID,
  name: "news",
  mode: "read_write" as const,
  channelType: "text" as const,
  isPrivate: false,
  unreadCount: 0,
  categoryId: null,
  topic: null,
  icon: null,
  pinnedCount: 0,
  removedMemberMayRead: false,
};

beforeEach(() => {
  vi.mocked(scopedChannelAccess).mockReset();
  vi.mocked(scopedGrantChannelAccess).mockReset();
  vi.mocked(scopedRevokeChannelAccess).mockReset();
  vi.mocked(scopedSpaceChannels).mockReset();
  vi.mocked(scopedChannelAccess).mockResolvedValue({ grants: [EVERYONE_GRANT] });
  vi.mocked(scopedSpaceChannels).mockResolvedValue({ channels: [CHANNEL], categories: [] });
});

describe("grantScopedChannelAccessAction", () => {
  it("grants through the bridge, then refetches the access list and the channel list", async () => {
    vi.mocked(scopedGrantChannelAccess).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    const result = await grantScopedChannelAccessAction(
      store,
      SPACE_ID,
      CHANNEL_ID,
      { kind: "everyone" },
      "read_only",
      null,
    );

    expect(result).toEqual({ ok: true });
    expect(scopedGrantChannelAccess).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      { kind: "everyone" },
      "read_only",
      null,
    );
    expect(store.getState().entries[scopedChannelAccessKey(SPACE_ID, CHANNEL_ID)]).toMatchObject({
      kind: "channelAccess",
      status: "ready",
      grants: [EVERYONE_GRANT],
    });
    expect(store.getState().entries[scopedChannelsKey(SPACE_ID)]).toMatchObject({
      kind: "channels",
      channels: [CHANNEL],
    });
  });

  it("passes an explicit history choice through to the bridge", async () => {
    vi.mocked(scopedGrantChannelAccess).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    await grantScopedChannelAccessAction(
      store,
      SPACE_ID,
      CHANNEL_ID,
      { kind: "role", roleId: "d".repeat(64) },
      "read_write",
      "from_grant",
    );

    expect(scopedGrantChannelAccess).toHaveBeenCalledWith(
      SPACE_ID,
      CHANNEL_ID,
      { kind: "role", roleId: "d".repeat(64) },
      "read_write",
      "from_grant",
    );
  });

  it("surfaces the bridge's own error code and writes nothing", async () => {
    vi.mocked(scopedGrantChannelAccess).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await grantScopedChannelAccessAction(
      store,
      SPACE_ID,
      CHANNEL_ID,
      { kind: "role", roleId: "d".repeat(64) },
      "read_write",
      null,
    );

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedChannelAccess).not.toHaveBeenCalled();
    expect(scopedSpaceChannels).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});

describe("revokeScopedChannelAccessAction", () => {
  it("revokes by grant id, then refetches the access list and the channel list", async () => {
    vi.mocked(scopedRevokeChannelAccess).mockResolvedValue({ operationId: "e".repeat(64) });
    const store = createScopedSpaceQueryStore();

    const result = await revokeScopedChannelAccessAction(store, SPACE_ID, CHANNEL_ID, OPERATION_ID);

    expect(result).toEqual({ ok: true });
    expect(scopedRevokeChannelAccess).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, OPERATION_ID);
    expect(scopedChannelAccess).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    expect(scopedSpaceChannels).toHaveBeenCalledWith(SPACE_ID);
  });

  it("surfaces a grant that is no longer live as its typed refusal", async () => {
    vi.mocked(scopedRevokeChannelAccess).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    const result = await revokeScopedChannelAccessAction(store, SPACE_ID, CHANNEL_ID, OPERATION_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_found" });
    expect(scopedChannelAccess).not.toHaveBeenCalled();
  });
});
