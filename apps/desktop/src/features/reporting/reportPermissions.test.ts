import { expect, it } from "vitest";
import {
  holdsReportModeration,
  reportInvalidationSpace,
  staffAccountIds,
  type StaffMember,
  type StaffRole,
} from "./reportPermissions";
it("the queue/inbox contract ignores attachment, call, governance and channel scopes", () => {
  expect(reportInvalidationSpace({ kind: "space", spaceId: "a" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceChannel", spaceId: "a", channelId: "c" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spacePresence", spaceId: "a" })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceMemberProfiles", spaceId: "a", accountIds: null })).toBeNull();
  expect(reportInvalidationSpace({ kind: "spaceReports", spaceId: "b" })).toBe("b");
});

const member = (accountId: string, over: Partial<StaffMember> = {}): StaffMember => ({
  accountId,
  isOwner: false,
  isAdmin: false,
  roleIds: [],
  ...over,
});
const ROLES: StaffRole[] = [
  { roleId: "mod", permissions: ["pin_messages", "kick"] },
  { roleId: "pinner", permissions: ["pin_messages", "manage_channels"] },
  { roleId: "cleaner", permissions: ["delete_others_messages"] },
];

it("the owner, an Admin and a holder of delete, kick or ban through a role cannot be reported", () => {
  expect(holdsReportModeration(member("o", { isOwner: true }), ROLES)).toBe(true);
  expect(holdsReportModeration(member("a", { isAdmin: true }), ROLES)).toBe(true);
  expect(holdsReportModeration(member("m", { roleIds: ["mod"] }), ROLES)).toBe(true);
  expect(holdsReportModeration(member("c", { roleIds: ["pinner", "cleaner"] }), ROLES)).toBe(true);
});

it("a plain member, and one whose roles hold no report moderation, can be reported", () => {
  expect(holdsReportModeration(member("p"), ROLES)).toBe(false);
  expect(holdsReportModeration(member("p", { roleIds: ["pinner"] }), ROLES)).toBe(false);
  expect(holdsReportModeration(member("p", { roleIds: ["deleted-role"] }), ROLES)).toBe(false);
});

it("lists the staff among the members once per members and roles list", () => {
  const members = [member("o", { isOwner: true }), member("p"), member("m", { roleIds: ["mod"] })];
  const staff = staffAccountIds(members, ROLES);
  expect([...staff].sort()).toEqual(["m", "o"]);
  expect(staffAccountIds(members, ROLES)).toBe(staff);
  expect(staffAccountIds(members, [...ROLES])).not.toBe(staff);
});
