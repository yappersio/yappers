import { describe, expect, it, vi } from "vitest";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { HubMenuCheckboxItem, HubMenuSubmenu } from "../../shared/ui/primitive/menuModel";

import { canGrantBotMirror, memberRolesSubmenu } from "./memberRowActions";

const role = (roleId: string, permissions: ScopedRoleSummary["permissions"]): ScopedRoleSummary =>
  ({ roleId, name: `Role ${roleId}`, permissions, memberCount: 0 }) as ScopedRoleSummary;
const MOD = role("mod", ["kick", "ban"]);
const PINNER = role("pin", ["pin_messages"]);
const ROLES = [MOD, PINNER];

const member = (over: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember =>
  ({ accountId: "m", isOwner: false, isLocal: false, isAdmin: false, roleIds: [], ...over }) as ScopedSpaceMember;

const MANAGER = { isOwner: false, permissions: ["manage_roles", "pin_messages"] as const };
const submenu = (entry: ReturnType<typeof memberRolesSubmenu>) => entry as HubMenuSubmenu;
const items = (entry: ReturnType<typeof memberRolesSubmenu>) => submenu(entry).items as HubMenuCheckboxItem[];

it("offers the mirror grant only for a manageable bot that needs it", () => {
  const bot = member({ automated: true });
  const owner = { isOwner: true, permissions: ["manage_roles", "mirror_space"] as const };
  expect(canGrantBotMirror(bot, owner, [])).toBe(true);
  expect(canGrantBotMirror(member(), owner, [])).toBe(false);
  expect(canGrantBotMirror(bot, MANAGER, [])).toBe(false);
  expect(canGrantBotMirror({ ...bot, roleIds: ["r"] }, owner, [role("r", ["mirror_space"])])).toBe(false);
});

describe("memberRolesSubmenu", () => {
  it("lists every role as a checkable item, checked for the roles the member holds", () => {
    const entry = memberRolesSubmenu(
      { member: member({ roleIds: ["pin"] }), name: "Ada" },
      MANAGER, MANAGER.permissions, ROLES, "Roles", vi.fn(),
    );
    expect(submenu(entry).label).toBe("Roles");
    expect(items(entry).map((item) => [item.label, item.checked])).toEqual([
      ["Role mod", false],
      ["Role pin", true],
    ]);
  });

  it("disables a role carrying a permission the reader lacks, unless the member holds it", () => {
    const view = { member: member({ roleIds: [] }), name: "Ada" };
    expect(items(memberRolesSubmenu(view, MANAGER, MANAGER.permissions, ROLES, "Roles", vi.fn())).map((i) => i.disabled)).toEqual([true, false]);
    const holds = { member: member({ roleIds: ["mod"] }), name: "Ada" };
    expect(items(memberRolesSubmenu(holds, MANAGER, MANAGER.permissions, ROLES, "Roles", vi.fn()))[0]?.disabled).toBe(false);
  });

  it("toggles through the callback with the new state", () => {
    const toggle = vi.fn();
    const entry = memberRolesSubmenu({ member: member(), name: "Ada" }, MANAGER, MANAGER.permissions, ROLES, "Roles", toggle);
    items(entry)[1]?.onCheckedChange(true);
    expect(toggle).toHaveBeenCalledWith(PINNER, true);
  });

  it("is absent for a reader who may not manage roles, or a Space with none", () => {
    const view = { member: member(), name: "Ada" };
    const plain = { isOwner: false, permissions: ["kick"] as const };
    expect(memberRolesSubmenu(view, plain, plain.permissions, ROLES, "Roles", vi.fn())).toBeNull();
    expect(memberRolesSubmenu(view, MANAGER, MANAGER.permissions, [], "Roles", vi.fn())).toBeNull();
  });

  it("is absent on the owner's row for anyone but the owner", () => {
    const view = { member: member({ isOwner: true }), name: "Boss" };
    expect(memberRolesSubmenu(view, MANAGER, MANAGER.permissions, ROLES, "Roles", vi.fn())).toBeNull();
    const owner = { isOwner: true, permissions: ["manage_roles"] as const };
    expect(memberRolesSubmenu(view, owner, owner.permissions, ROLES, "Roles", vi.fn())).not.toBeNull();
  });
});
