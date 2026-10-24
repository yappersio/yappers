// G7-01: a changed member card patches its row of the loaded member list in place, so one card
// costs the rows it names, never a reload of every page.

import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

/**
 * `members` with each row of `rows` put in place of the loaded row of the same account, in the
 * list's own order. A row of an account not loaded is left out: its page reads it fresh. The same
 * array when nothing changed, so an unchanged list renders nothing again.
 */
export function patchMemberRows(
  members: ScopedSpaceMember[],
  rows: readonly ScopedSpaceMember[],
): ScopedSpaceMember[] {
  const fresh = new Map(rows.map((row) => [row.accountId, row]));
  let changed = false;
  const patched = members.map((member) => {
    const row = fresh.get(member.accountId);
    if (row === undefined || sameMember(member, row)) return member;
    changed = true;
    return row;
  });
  return changed ? patched : members;
}

function sameMember(left: ScopedSpaceMember, right: ScopedSpaceMember): boolean {
  return (
    left.displayName === right.displayName &&
    left.hasAvatar === right.hasAvatar &&
    left.photoHash === right.photoHash &&
    left.profileRevision === right.profileRevision &&
    left.isOwner === right.isOwner &&
    left.isLocal === right.isLocal &&
    left.isAdmin === right.isAdmin &&
    left.membershipOperationId === right.membershipOperationId &&
    left.roleIds.length === right.roleIds.length &&
    left.roleIds.every((roleId, index) => roleId === right.roleIds[index])
  );
}
