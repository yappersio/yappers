import { describe, expect, it } from "vitest";

import type {
  ScopedChannelPermissionOverride,
  ScopedChannelPermissions,
} from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";

import {
  addableScopedTargets,
  choicesInheritAll,
  choicesOfOverride,
  listedScopedOverrides,
  overrideOfChoices,
  scopedChannelCapabilities,
  scopedChoiceOffered,
  scopedChannelKeepsOwnPermissions,
} from "./scopedChannelPermissionsModel";

const MODS = "a".repeat(64);
const GUESTS = "b".repeat(64);
const DELETED = "c".repeat(64);

function role(roleId: string): ScopedRoleSummary {
  return {
    roleId,
    name: roleId.slice(0, 4),
    permissions: [],
    color: null,
    badge: null,
    hoist: false,
    memberCount: 0,
  };
}

const ROLES = [role(MODS), role(GUESTS)];

function channel(permissions: ScopedChannelPermissions["permissions"]): ScopedChannelPermissions {
  return { permissions, everyone: [], overrides: [], synced: false, categoryId: null };
}

describe("scopedChannelKeepsOwnPermissions", () => {
  it("is true only for a channel in a category that is not synced with it", () => {
    expect(scopedChannelKeepsOwnPermissions({ synced: false, categoryId: "cat" })).toBe(true);
    expect(scopedChannelKeepsOwnPermissions({ synced: true, categoryId: "cat" })).toBe(false);
    expect(scopedChannelKeepsOwnPermissions({ synced: false, categoryId: null })).toBe(false);
    expect(scopedChannelKeepsOwnPermissions(null)).toBe(false);
  });
});

describe("scopedChannelCapabilities", () => {
  it("follows the channel's permissions, not the Space's, once the backend states them", () => {
    const space = ["attach_files", "pin_messages", "stream"] as const;
    expect(scopedChannelCapabilities(space, channel(["attach_files"]))).toEqual({
      pin: false,
      react: false,
      attachFiles: true,
      stream: false,
    });
    expect(scopedChannelCapabilities([], channel(["pin_messages", "stream"]))).toEqual({
      pin: true,
      react: false,
      attachFiles: false,
      stream: true,
    });
  });

  it("lets a channel's override allow or deny reactions over the Space's word (R5-C-02)", () => {
    expect(scopedChannelCapabilities([], channel(["add_reactions"])).react).toBe(true);
    expect(scopedChannelCapabilities(["add_reactions"], channel([])).react).toBe(false);
    expect(scopedChannelCapabilities(["add_reactions"], null).react).toBe(true);
  });

  it("falls back to the Space's permissions until the channel's answer arrives", () => {
    expect(scopedChannelCapabilities(["pin_messages"], null)).toEqual({
      pin: true,
      react: false,
      attachFiles: false,
      stream: false,
    });
  });
});

describe("override choices", () => {
  const override: ScopedChannelPermissionOverride = {
    target: { kind: "role", roleId: MODS },
    allow: ["attach_files"],
    deny: ["pin_messages", "stream"],
  };

  it("reads a rule as one choice per permission and writes the same lists back", () => {
    const choices = choicesOfOverride(override);
    expect(choices).toEqual({
      add_reactions: "inherit",
      attach_files: "allow",
      pin_messages: "deny",
      stream: "deny",
    });
    expect(overrideOfChoices(choices)).toEqual({
      allow: ["attach_files"],
      deny: ["pin_messages", "stream"],
    });
  });

  it("inherits everything for no rule, which writes two empty lists", () => {
    const choices = choicesOfOverride(null);
    expect(choicesInheritAll(choices)).toBe(true);
    expect(overrideOfChoices(choices)).toEqual({ allow: [], deny: [] });
  });
});

describe("the rule list", () => {
  const everyone: ScopedChannelPermissionOverride = {
    target: { kind: "everyone" },
    allow: [],
    deny: ["stream"],
  };
  const guests: ScopedChannelPermissionOverride = {
    target: { kind: "role", roleId: GUESTS },
    allow: ["attach_files"],
    deny: [],
  };
  const mods: ScopedChannelPermissionOverride = {
    target: { kind: "role", roleId: MODS },
    allow: [],
    deny: [],
  };
  const deleted: ScopedChannelPermissionOverride = {
    target: { kind: "role", roleId: DELETED },
    allow: ["stream"],
    deny: [],
  };

  it("lists everyone first, then roles in the Space's order, without cleared or unknown rules", () => {
    expect(listedScopedOverrides([guests, mods, deleted, everyone], ROLES)).toEqual([everyone, guests]);
  });

  it("offers the targets no active rule names yet", () => {
    expect(addableScopedTargets([everyone, guests, mods], ROLES)).toEqual([
      { kind: "role", roleId: MODS },
    ]);
    expect(addableScopedTargets([], ROLES)).toEqual([
      { kind: "everyone" },
      { kind: "role", roleId: MODS },
      { kind: "role", roleId: GUESTS },
    ]);
  });
});

describe("scopedChoiceOffered", () => {
  it("leaves a permission the reader lacks at Default only", () => {
    expect(scopedChoiceOffered("stream", "inherit", [])).toBe(true);
    expect(scopedChoiceOffered("stream", "allow", [])).toBe(false);
    expect(scopedChoiceOffered("stream", "deny", [])).toBe(false);
    expect(scopedChoiceOffered("stream", "deny", ["stream"])).toBe(true);
  });
});
