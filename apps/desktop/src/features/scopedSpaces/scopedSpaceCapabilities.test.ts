import { describe, expect, it } from "vitest";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";

import { scopedMayMirror, scopedSpaceCapabilities, showKeysNeedUpdateBanner } from "./scopedSpaceCapabilities";

const EVERY_PERMISSION: ScopedPermission[] = [
  "add_reactions",
  "ban",
  "delete_others_messages",
  "invite",
  "join_voice",
  "kick",
  "manage_channels",
  "manage_roles",
  "manage_sounds",
  "manage_space",
  "moderate_messages",
  "send_message",
  "speak",
  "unban",
  "view_channel",
];

const DEFAULTS: ScopedPermission[] = [
  "add_reactions",
  "join_voice",
  "send_message",
  "speak",
  "view_channel",
];

describe("scopedSpaceCapabilities", () => {
  it("gives the owner everything, and deleting the Space only to the owner", () => {
    expect(scopedSpaceCapabilities({ isOwner: true, permissions: EVERY_PERMISSION })).toEqual({
      manageChannels: true,
      manageSpace: true,
      invite: true,
      manageRoles: true,
      manageSounds: true,
      moderateMessages: true,
      moderationLog: true,
      deleteSpace: true,
    });
  });

  it("gives an Admin every permission but not the deletion of the Space", () => {
    const admin = scopedSpaceCapabilities({ isOwner: false, permissions: EVERY_PERMISSION });
    expect(admin.manageChannels).toBe(true);
    expect(admin.manageSpace).toBe(true);
    expect(admin.invite).toBe(true);
    expect(admin.manageRoles).toBe(true);
    expect(admin.moderateMessages).toBe(true);
    expect(admin.deleteSpace).toBe(false);
  });

  it("gives a plain member none of them", () => {
    expect(scopedSpaceCapabilities({ isOwner: false, permissions: DEFAULTS })).toEqual({
      manageChannels: false,
      manageSpace: false,
      invite: false,
      manageRoles: false,
      manageSounds: false,
      moderateMessages: false,
      moderationLog: false,
      deleteSpace: false,
    });
  });

  it("follows each permission on its own, as a role that grants only one does", () => {
    const only = (permission: ScopedPermission) =>
      scopedSpaceCapabilities({ isOwner: false, permissions: [...DEFAULTS, permission] });
    expect(only("manage_channels")).toMatchObject({ manageChannels: true, manageSpace: false, invite: false });
    expect(only("manage_space")).toMatchObject({ manageChannels: false, manageSpace: true, invite: false });
    expect(only("invite")).toMatchObject({ manageChannels: false, manageSpace: false, invite: true });
    expect(only("manage_roles")).toMatchObject({ manageRoles: true, manageChannels: false });
    expect(only("manage_sounds")).toMatchObject({ manageSounds: true, manageSpace: false });
    // The word filter and its queue belong to `moderate_messages` alone (test round 1, T34b).
    expect(only("moderate_messages")).toMatchObject({
      moderateMessages: true,
      moderationLog: true,
      manageSpace: false,
      manageRoles: false,
    });
    expect(only("delete_others_messages").moderateMessages).toBe(false);
  });

  it("gives nothing while the Space is not known", () => {
    expect(scopedSpaceCapabilities(null)).toEqual({
      manageChannels: false,
      manageSpace: false,
      invite: false,
      manageRoles: false,
      manageSounds: false,
      moderateMessages: false,
      moderationLog: false,
      deleteSpace: false,
    });
  });
});

describe("scopedMayMirror", () => {
  it("lets the owner, a manage_space holder and a mirror_space holder mirror, and no plain member", () => {
    expect(scopedMayMirror({ isOwner: true, permissions: DEFAULTS })).toBe(true);
    expect(scopedMayMirror({ isOwner: false, permissions: [...DEFAULTS, "manage_space"] })).toBe(true);
    expect(scopedMayMirror({ isOwner: false, permissions: [...DEFAULTS, "mirror_space"] })).toBe(true);
    expect(scopedMayMirror({ isOwner: false, permissions: DEFAULTS })).toBe(false);
    expect(scopedMayMirror({ isOwner: false, permissions: [...DEFAULTS, "manage_channels", "manage_roles"] })).toBe(false);
    expect(scopedMayMirror(null)).toBe(false);
  });
});

describe("showKeysNeedUpdateBanner", () => {
  const space = (overrides: Partial<Parameters<typeof showKeysNeedUpdateBanner>[0] & object> = {}) =>
    ({ isOwner: false, isAdmin: false, permissions: DEFAULTS, keysNeedUpdate: true, ...overrides });

  it("shows to a manager of a Space that needs a key update", () => {
    expect(showKeysNeedUpdateBanner(space({ isOwner: true }))).toBe(true);
    expect(showKeysNeedUpdateBanner(space({ isAdmin: true }))).toBe(true);
    expect(showKeysNeedUpdateBanner(space({ permissions: [...DEFAULTS, "manage_roles"] }))).toBe(true);
  });

  it("stays hidden for plain members, current Spaces and unknown Spaces", () => {
    expect(showKeysNeedUpdateBanner(space())).toBe(false);
    expect(showKeysNeedUpdateBanner(space({ isOwner: true, keysNeedUpdate: false }))).toBe(false);
    expect(showKeysNeedUpdateBanner(null)).toBe(false);
  });
});
