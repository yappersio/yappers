import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedAcceptOwnership,
  scopedAppointAdmin,
  scopedAssignRole,
  scopedCloseOwnershipOffer,
  scopedDefineRole,
  scopedDeleteRole,
  scopedOfferOwnership,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedUnassignRole,
  scopedUpdateRole,
} from "../../bridge/scopedRolesBridge";
import { scopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { scopedListSpaces, scopedSpaceMembersPage } from "../../bridge/scopedSpacesBridge";

import {
  acceptScopedOwnershipAction,
  appointScopedAdminAction,
  declineScopedOwnershipOfferAction,
  defineScopedRoleAction,
  grantBotMirror,
  deleteScopedRoleAction,
  offerScopedOwnershipAction,
  removeScopedAdminAction,
  setScopedMemberRoleAction,
  updateScopedRoleAction,
  withdrawScopedOwnershipOfferAction,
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
  scopedOfferOwnership: vi.fn(),
  scopedAcceptOwnership: vi.fn(),
  scopedCloseOwnershipOffer: vi.fn(),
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
  automated: false,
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
  vi.mocked(scopedOfferOwnership).mockReset();
  vi.mocked(scopedAcceptOwnership).mockReset();
  vi.mocked(scopedCloseOwnershipOffer).mockReset();
  vi.mocked(scopedSpaceModeration).mockReset();
  vi.mocked(scopedListSpaces).mockReset();
  vi.mocked(scopedSpaceMembersPage).mockReset();
  vi.mocked(scopedSpaceRoles).mockResolvedValue({ roles: [MODERATORS], offers: [] });
  vi.mocked(scopedSpaceMembersPage).mockResolvedValue({ members: [MEMBER], next: null, total: 1, bots: 0 });
  vi.mocked(scopedListSpaces).mockResolvedValue({ spaces: [], syncing: [] });
});

describe("grantBotMirror", () => {
  it("creates a dedicated mirror role even if a broader one has the same name", async () => {
    vi.mocked(scopedSpaceRoles).mockResolvedValue({ roles: [{ ...MODERATORS, name: "Mirror Space",
      permissions: ["mirror_space", "kick"] }], offers: [] });
    vi.mocked(scopedDefineRole).mockResolvedValue({ roleId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();
    const result = await grantBotMirror(store, SPACE_ID, ACCOUNT_ID, "Mirror Space");
    expect(result.ok).toBe(true);
    expect(scopedDefineRole).toHaveBeenCalledWith(SPACE_ID, "Mirror Space", ["mirror_space"], PLAIN);
    expect(scopedAssignRole).toHaveBeenCalledExactlyOnceWith(SPACE_ID, OPERATION_ID, ACCOUNT_ID);
  });
  it("reuses an existing mirror-only role regardless of language", async () => {
    vi.mocked(scopedSpaceRoles).mockResolvedValue({ roles: [{ ...MODERATORS, name: "Yansıt", permissions: ["mirror_space"] }], offers: [] });
    await grantBotMirror(createScopedSpaceQueryStore(), SPACE_ID, ACCOUNT_ID, "Mirror Space");
    expect(scopedDefineRole).not.toHaveBeenCalled();
    expect(scopedAssignRole).toHaveBeenCalledWith(SPACE_ID, ROLE_ID, ACCOUNT_ID);
  });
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

const MODERATION = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: true,
  canPurge: false,
  canPrune: false,
  canSetNewMemberWait: false,
  newMemberWaitMinutes: 0,
  canTimeOut: false,
  canSetJoinGuard: false,
  lockdown: false,
  joinMaxJoins: 0,
  joinPerMinutes: 0,
  timedOut: [],
};

describe(".offerScopedOwnershipAction", () => {
  it("offers with the root password, then refetches roles, members, the Space list and moderation", async () => {
    vi.mocked(scopedOfferOwnership).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(MODERATION);
    const store = createScopedSpaceQueryStore();

    await expect(
      offerScopedOwnershipAction(store, SPACE_ID, ACCOUNT_ID, "pw"),
    ).resolves.toEqual({ ok: true });

    expect(scopedOfferOwnership).toHaveBeenCalledWith(SPACE_ID, ACCOUNT_ID, "pw");
    expect(scopedSpaceMembersPage).toHaveBeenCalledWith(SPACE_ID, null, 500);
    expect(scopedListSpaces).toHaveBeenCalledTimes(1);
    expect(scopedSpaceModeration).toHaveBeenCalledWith(SPACE_ID);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({ kind: "roles" });
    expect(store.getState().entries[scopedMembersKey(SPACE_ID)]).toMatchObject({ kind: "members" });
    expect(store.getState().entries[SCOPED_SPACE_LIST_KEY]).toMatchObject({ kind: "spaceList" });
    expect(store.getState().entries[scopedModerationKey(SPACE_ID)]).toMatchObject({ kind: "moderation" });
  });

  it("passes a device with no password as null and surfaces a refusal's own code", async () => {
    vi.mocked(scopedOfferOwnership).mockRejectedValue({ code: "scoped_ownership_offer_not_owner" });
    const store = createScopedSpaceQueryStore();

    await expect(
      offerScopedOwnershipAction(store, SPACE_ID, ACCOUNT_ID, ""),
    ).resolves.toEqual({
      ok: false,
      errorCode: "scoped_ownership_offer_not_owner",
    });
    expect(scopedOfferOwnership).toHaveBeenCalledWith(SPACE_ID, ACCOUNT_ID, undefined);
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(scopedListSpaces).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});

describe("withdrawScopedOwnershipOfferAction/declineScopedOwnershipOfferAction", () => {
  it("closes the offer with the root password and refetches the role list", async () => {
    vi.mocked(scopedCloseOwnershipOffer).mockResolvedValue({ operationId: OPERATION_ID });
    const store = createScopedSpaceQueryStore();

    await expect(
      withdrawScopedOwnershipOfferAction(store, SPACE_ID, OPERATION_ID, "pw"),
    ).resolves.toEqual({ ok: true });
    await expect(
      declineScopedOwnershipOfferAction(store, SPACE_ID, OPERATION_ID, ""),
    ).resolves.toEqual({ ok: true });

    expect(scopedCloseOwnershipOffer).toHaveBeenNthCalledWith(1, SPACE_ID, OPERATION_ID, "pw");
    expect(scopedCloseOwnershipOffer).toHaveBeenNthCalledWith(2, SPACE_ID, OPERATION_ID, undefined);
    expect(store.getState().entries[scopedRolesKey(SPACE_ID)]).toMatchObject({ kind: "roles" });
  });

  it("surfaces a closed offer's own code and writes nothing", async () => {
    vi.mocked(scopedCloseOwnershipOffer).mockRejectedValue({ code: "scoped_ownership_offer_closed" });
    const store = createScopedSpaceQueryStore();

    await expect(
      withdrawScopedOwnershipOfferAction(store, SPACE_ID, OPERATION_ID, "pw"),
    ).resolves.toEqual({ ok: false, errorCode: "scoped_ownership_offer_closed" });
    expect(store.getState().entries).toEqual({});
  });
});

describe("acceptScopedOwnershipAction", () => {
  it("accepts with the root password and refetches roles, members, the Space list and moderation", async () => {
    vi.mocked(scopedAcceptOwnership).mockResolvedValue({ operationId: OPERATION_ID });
    vi.mocked(scopedSpaceModeration).mockResolvedValue(MODERATION);
    const summary = {
      spaceId: SPACE_ID,
      name: "Tokyo Crew",
      permissions: [],
      isMember: true,
      channelCount: 1,
      avatar: null,
      archived: false,
      keysNeedUpdate: false,
    };
    const store = createScopedSpaceQueryStore();
    store.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 0,
      errorCode: null,
      spaces: [{ ...summary, ownerAccountId: "f".repeat(64), isOwner: false, isAdmin: true }],
      syncing: [],
    });
    vi.mocked(scopedListSpaces).mockResolvedValue({
      spaces: [{ ...summary, ownerAccountId: ACCOUNT_ID, isOwner: true, isAdmin: false }],
      syncing: [],
    });

    await expect(
      acceptScopedOwnershipAction(store, SPACE_ID, OPERATION_ID, "pw"),
    ).resolves.toEqual({ ok: true });

    expect(scopedAcceptOwnership).toHaveBeenCalledWith(SPACE_ID, OPERATION_ID, "pw");
    expect(scopedSpaceMembersPage).toHaveBeenCalledWith(SPACE_ID, null, 500);
    const list = store.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(list?.kind === "spaceList" ? list.spaces[0] : null).toMatchObject({
      isOwner: true,
      isAdmin: false,
      ownerAccountId: ACCOUNT_ID,
    });
  });

  it("surfaces a closed offer's own code and refetches nothing", async () => {
    vi.mocked(scopedAcceptOwnership).mockRejectedValue({ code: "scoped_ownership_offer_closed" });
    const store = createScopedSpaceQueryStore();

    await expect(
      acceptScopedOwnershipAction(store, SPACE_ID, OPERATION_ID, ""),
    ).resolves.toEqual({ ok: false, errorCode: "scoped_ownership_offer_closed" });
    expect(scopedSpaceMembersPage).not.toHaveBeenCalled();
    expect(scopedListSpaces).not.toHaveBeenCalled();
    expect(store.getState().entries).toEqual({});
  });
});
