import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedAppointAdmin,
  scopedAssignRole,
  scopedDefineRole,
  scopedDeleteRole,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedTransferOwnership,
  scopedUnassignRole,
  scopedUpdateRole,
} from "../../bridge/scopedRolesBridge";
import { scopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { scopedListSpaces, scopedSpaceMembersPage } from "../../bridge/scopedSpacesBridge";

import {
  appointScopedAdminAction,
  defineScopedRoleAction,
  deleteScopedRoleAction,
  removeScopedAdminAction,
  setScopedMemberRoleAction,
  transferScopedOwnershipAction,
  updateScopedRoleAction,
} from "./scopedRoleActions";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../bridge/scopedRolesBridge", () => ({
  scopedSpaceRoles: vi.fn(),
  scopedDefineRole: vi.fn(),
  scopedUpdateRole: vi.fn(),
  scopedDeleteRole: vi.fn(),
  scopedAssignRole: vi.fn(),
  scopedUnassignRole: vi.fn(),
  scopedAppointAdmin: vi.fn(),
  scopedRemoveAdmin: vi.fn(),
  scopedTransferOwnership: vi.fn(),
}));
vi.mock("../../bridge/scopedModerationBridge", () => ({
  scopedSpaceModeration: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedListSpaces: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedCreateChannel: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const ROLE_ID = "b".repeat(64);
const ACCOUNT_ID = "c".repeat(64);
const OPERATION_ID = "d".repeat(64);

const MODERATORS = {
  roleId: ROLE_ID,
  name: "Moderators",
  permissions: ["kick" as const],
  color: 0x3498db,
  badge: "crossed-swords",
  hoist: true,
  memberCount: 1,
};
const PLAIN = { color: null, badge: null, hoist: false };
const MEMBER = {
  accountId: ACCOUNT_ID,
  isOwner: false,
  isLocal: false,
  displayName: null,
  membershipOperationId: "e".repeat(64),
  isAdmin: false,
  roleIds: [ROLE_ID],
  hasAvatar: false,
  photoHash: null,
  profileRevision: null,
};

beforeEach(() => {
  vi.mocked(scopedSpaceRoles).mockReset();
  vi.mocked(scopedDefineRole).mockReset();
  vi.mocked(scopedUpdateRole).mockReset();
  vi.mocked(scopedDeleteRole).mockReset();
  vi.mocked(scopedAssignRole).mockReset();
  vi.mocked(scopedUnassignRole).mockReset();
  vi.mocked(scopedAppointAdmin).mockReset();
  vi.mocked(scopedRemoveAdmin).mockReset();
  vi.mocked(scopedTransferOwnership).mockReset();
  vi.mocked(scopedSpaceModeration).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedSpaceMembersPage).mockReset();
  vi.mocked(scopedSpaceRoles).mockResolvedValue({ roles: [MODERATORS] });
  vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [MEMBER], next: null, total: 1 });
  vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });
});

describe("defineScopedRoleAction", () => {
  it("defines the role through the bridge, then refetches the role list only", async () => {
    vi.mocked(scopedDefineRole).mockResolvedValue({ roleId: ROLE_ID });
    const store = createScopedSpaceQueryStore();

    const result = await defineScopedRoleAction(store, SPACE_ID, "Moderators", ["kick"], PLAIN);

    expect(result).toEqual({ ok: true });
    expect(scopedDefineRole).toHaveBeenCalledWith(SPACE_ID, "Moderators", ["kick"], PLAIN);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      kind: "roles",
      status: "ready",
      roles: [MODERATORS],
    });
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(scopedListSpaces).not.toHaveBeenCalled();
  });

  it("surfaces the bridge's own error code and writes nothing", async () => {
    vi.mocked(scopedDefineRole).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await defineScopedRoleAction(store, SPACE_ID, "Moderators", ["kick"], PLAIN);

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedSpaceRoles).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });

  it("passes the look it is given", async () => {
    vi.mocked(scopedDefineRole).mockResolvedValue({ roleId: ROLE_ID });
    const look = { color: 0xe74c3c, badge: "crown", hoist: true };

    await defineScopedRoleAction(createScopedSpaceQueryStore(), SPACE_ID, "Mods", [], look);

    expect(scopedDefineRole).toHaveBeenCalledWith(SPACE_ID, "Mods", [], look);
  });
});

describe("updateScopedRoleAction/deleteScopedRoleAction", () => {
  it("updates the role, then refetches the role list and the local account's own permissions", async () => {
    vi.mocked(scopedUpdateRole).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    const result = await updateScopedRoleAction(
      store,
      SPACE_ID,
      ROLE_ID,
      "Mods",
      ["ban", "kick"],
      PLAIN,
    );

    expect(result).toEqual({ ok: true });
    expect(scopedUpdateRole).toHaveBeenCalledWith(
      SPACE_ID,
      ROLE_ID,
      "Mods",
      ["ban", "kick"],
      PLAIN,
    );
    expect(scopedSpaceRoles).toHaveBeenCalledWith(SPACE_ID);
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
  });

  it("sends the whole look it is given, and a cleared colour and badge as null", async () => {
    vi.mocked(scopedUpdateRole).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();
    const look = { color: 0x3498db, badge: "crossed-swords", hoist: true };

    await updateScopedRoleAction(store, SPACE_ID, ROLE_ID, "Mods", ["kick"], look);
    expect(scopedUpdateRole).toHaveBeenLastCalledWith(SPACE_ID, ROLE_ID, "Mods", ["kick"], look);

    await updateScopedRoleAction(store, SPACE_ID, ROLE_ID, "Mods", ["kick"], PLAIN);
    expect(scopedUpdateRole).toHaveBeenLastCalledWith(SPACE_ID, ROLE_ID, "Mods", ["kick"], PLAIN);
  });

  it("deletes the role, then refetches the roles, the member rows and the Space list", async () => {
    vi.mocked(scopedDeleteRole).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    const result = await deleteScopedRoleAction(store, SPACE_ID, ROLE_ID);

    expect(result).toEqual({ ok: true });
    expect(scopedDeleteRole).toHaveBeenCalledWith(SPACE_ID, ROLE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toBeDefined();
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toBeDefined();
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toBeDefined();
  });

  it("surfaces a role that is gone as its own code", async () => {
    vi.mocked(scopedDeleteRole).mockRejectedValue({ code: "scoped_not_found" });
    const store = createScopedSpaceQueryStore();

    const result = await deleteScopedRoleAction(store, SPACE_ID, ROLE_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_not_found" });
    expect(scopedSpaceRoles).not.toHaveBeenCalled();
  });
});

describe("setScopedMemberRoleAction", () => {
  it("assigns when asked to give the role, then refetches the member rows and the roles", async () => {
    vi.mocked(scopedAssignRole).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedMemberRoleAction(store, SPACE_ID, ROLE_ID, ACCOUNT_ID, true);

    expect(result).toEqual({ ok: true });
    expect(scopedAssignRole).toHaveBeenCalledWith(SPACE_ID, ROLE_ID, ACCOUNT_ID);
    expect(scopedUnassignRole).not.toHaveBeenCalled();
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({
      kind: "members",
      status: "ready",
      members: [MEMBER],
    });
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({
      kind: "roles",
      roles: [MODERATORS],
    });
  });

  it("unassigns when asked to take the role off", async () => {
    vi.mocked(scopedUnassignRole).mockResolvedValue({ operationIds: [OPERATION_ID] });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedMemberRoleAction(store, SPACE_ID, ROLE_ID, ACCOUNT_ID, false);

    expect(result).toEqual({ ok: true });
    expect(scopedUnassignRole).toHaveBeenCalledWith(SPACE_ID, ROLE_ID, ACCOUNT_ID);
    expect(scopedAssignRole).not.toHaveBeenCalled();
  });

  it("renders nothing as done when the backend refuses", async () => {
    vi.mocked(scopedAssignRole).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await setScopedMemberRoleAction(store, SPACE_ID, ROLE_ID, ACCOUNT_ID, true);

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});

describe("appointScopedAdminAction/removeScopedAdminAction", () => {
  it("appoints and removes through the bridge, refetching the member rows only", async () => {
    vi.mocked(scopedAppointAdmin).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedRemoveAdmin).mockResolvedValue({ operationIds: [OPERATION_ID] });
    const store = createScopedSpaceQueryStore();

    await expect(appointScopedAdminAction(store, SPACE_ID, ACCOUNT_ID)).resolves.toEqual({
      ok: true,
    });
    await expect(removeScopedAdminAction(store, SPACE_ID, ACCOUNT_ID)).resolves.toEqual({
      ok: true,
    });

    expect(scopedAppointAdmin).toHaveBeenCalledWith(SPACE_ID, ACCOUNT_ID);
    expect(scopedRemoveAdmin).toHaveBeenCalledWith(SPACE_ID, ACCOUNT_ID);
    expect(scopedSpaceMembersPage).toHaveBeenCalledTimes(2);
    expect(scopedSpaceRoles).not.toHaveBeenCalled();
  });

  it("surfaces an owner-only refusal as its own code", async () => {
    vi.mocked(scopedAppointAdmin).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    await expect(appointScopedAdminAction(store, SPACE_ID, ACCOUNT_ID)).resolves.toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
  });
});

describe("transferScopedOwnershipAction", () => {
  it("transfers, then refetches the member rows, the Space list and moderation", async () => {
    vi.mocked(scopedTransferOwnership).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue({
      canKick: true,
      canBan: true,
      canUnban: true,
      canLeave: true,
      canPurge: false,
      canPrune: false,
      canSetNewMemberWait: false,
      newMemberWaitMinutes: 0,
      bans: [],
    });
    const store = createScopedSpaceQueryStore();

    await expect(transferScopedOwnershipAction(store, SPACE_ID, ACCOUNT_ID)).resolves.toEqual({ ok: true });

    expect(scopedTransferOwnership).toHaveBeenCalledWith(SPACE_ID, ACCOUNT_ID);
    expect(scopedSpaceMembersPage).toHaveBeenCalledWith(SPACE_ID, null, 500);
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(scopedSpaceModeration).toHaveBeenCalledWith(SPACE_ID);
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({ kind: "members" });
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({ kind: "spaceList" });
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({ kind: "moderation" });
  });

  it("leaves the store saying the reader no longer owns the Space", async () => {
    vi.mocked(scopedTransferOwnership).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue({
      canKick: true,
      canBan: true,
      canUnban: true,
      canLeave: true,
      canPurge: false,
      canPrune: false,
      canSetNewMemberWait: false,
      newMemberWaitMinutes: 0,
      bans: [],
    });
    const summary = {
      spaceId: SPACE_ID,
      name: "Tokyo Crew",
      permissions: [],
      isMember: true,
      channelCount: 1,
      avatar: null,
      archived: false,
      updateRequired: false,
    };
    const store = createScopedSpaceQueryStore();
    store.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 0,
      errorCode: null,
      spaces: [{ ...summary, ownerAccountId: "f".repeat(64), isOwner: true, isAdmin: false }],
      syncing: [],
    });
    vi.mocked(scopedListSpaces).mockResolvedValue({
      spaces: [{ ...summary, ownerAccountId: ACCOUNT_ID, isOwner: false, isAdmin: true }],
      syncing: [],
    });

    await transferScopedOwnershipAction(store, SPACE_ID, ACCOUNT_ID);

    const list = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(list?.kind === "spaceList" ? list.spaces[0] : null).toMatchObject({
      isOwner: false,
      isAdmin: true,
      ownerAccountId: ACCOUNT_ID,
    });
  });

  it("surfaces the refusal's own code and refetches nothing", async () => {
    vi.mocked(scopedTransferOwnership).mockRejectedValue({ code: "scoped_not_member" });
    const store = createScopedSpaceQueryStore();

    await expect(transferScopedOwnershipAction(store, SPACE_ID, ACCOUNT_ID)).resolves.toEqual({
      ok: false,
      errorCode: "scoped_not_member",
    });
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(scopedListSpaces).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});
