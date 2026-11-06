import { fullFromElsewhere, listenForInvalidations, type InvalidationScope } from "../../bridge/stateEvents";
export const REPORT_PERMISSIONS = ["delete_others_messages", "kick", "ban"] as const;
export function mayReadReports(permissions: readonly string[]): boolean {
  return REPORT_PERMISSIONS.some((p) => permissions.includes(p));
}

/** A Space member as far as the staff rule reads it. */
export interface StaffMember {
  accountId: string;
  isOwner: boolean;
  isAdmin: boolean;
  roleIds: readonly string[];
}

/** A role as far as the staff rule reads it. */
export interface StaffRole {
  roleId: string;
  permissions: readonly string[];
}

/**
 * Whether `member` holds report moderation (`grants_report_moderation`: delete others' messages,
 * kick or ban), and so cannot be reported (0.0.1 test #49): the owner and every Admin hold it, anyone
 * else through a role. Abuse by the Space's staff goes through reporting the Space.
 */
export function holdsReportModeration(member: StaffMember, roles: readonly StaffRole[]): boolean {
  if (member.isOwner || member.isAdmin) return true;
  return roles.some((role) => member.roleIds.includes(role.roleId) && mayReadReports(role.permissions));
}

const staffCache = new WeakMap<readonly StaffMember[], WeakMap<readonly StaffRole[], ReadonlySet<string>>>();

/**
 * The accounts among `members` that hold report moderation, remembered per members and roles list
 * so a message list asks it once, not once per row.
 */
export function staffAccountIds(
  members: readonly StaffMember[],
  roles: readonly StaffRole[],
): ReadonlySet<string> {
  let byRoles = staffCache.get(members);
  if (byRoles === undefined) {
    byRoles = new WeakMap();
    staffCache.set(members, byRoles);
  }
  let staff = byRoles.get(roles);
  if (staff === undefined) {
    staff = new Set(
      members.filter((member) => holdsReportModeration(member, roles)).map((m) => m.accountId),
    );
    byRoles.set(roles, staff);
  }
  return staff;
}

export function reportInvalidationSpace(scope: InvalidationScope): string | null {
  return scope.kind === "spaceReports" ? scope.spaceId : null;
}
/** Calls `changed` on each invalidation that can change `space`'s reports; returns the stop. */
export function onReportChanges(account: string, space: string, changed: () => void) {
  let stop: (() => void) | undefined;
  let stopped = false;
  listenForInvalidations((event) => {
    if ((event.accountId === null || event.accountId === account)
      && (fullFromElsewhere(event) || event.scopes.some((s) => reportInvalidationSpace(s) === space))) changed();
  }).then((unlisten) => {
    if (stopped) unlisten();
    else stop = unlisten;
  }, () => {});
  return () => {
    stopped = true;
    stop?.();
  };
}
