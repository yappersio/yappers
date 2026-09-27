// Pure view-model helpers for a channel's access list (ADR 0055 plan slice
// S36c, owner decisions 32 and 34): the three access choices a new channel
// takes, which members and roles a picker offers, the order the access list
// shows its grants in, and a grantee's display name. No React, no store or
// bridge calls -- plain functions over already-fetched data, like
// `scopedRoleModel.ts`.

import type {
  ScopedChannelAccessGrant,
  ScopedChannelGrantee,
} from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type {
  ScopedChannelAccessChoice,
  ScopedSpaceMember,
} from "../../bridge/scopedSpacesBridge";
import type { ScopedPermission } from "../../bridge/scopedValidation";

import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";
import { scopedAuthor, type ScopedAuthorNaming } from "./scopedTimelineAdapter";

/** A new channel's access choice, in the order the create dialog offers it. */
export const SCOPED_CHANNEL_ACCESS_KINDS = ["open", "private", "announcement"] as const;

export type ScopedChannelAccessKind = (typeof SCOPED_CHANNEL_ACCESS_KINDS)[number];

/** Whether the local account may change channels' access lists: `manage_channels`, which the owner and every Admin hold. */
export function canManageScopedChannels(permissions: readonly ScopedPermission[]): boolean {
  return permissions.includes("manage_channels");
}

/** A stable identity for `grantee` within one Space: a member by account, a role by id. */
export function scopedGranteeKey(grantee: ScopedChannelGrantee): string {
  switch (grantee.kind) {
    case "member":
      return `member:${grantee.accountId}`;
    case "role":
      return `role:${grantee.roleId}`;
    case "everyone":
      return "everyone";
  }
}

function memberGrantee(member: ScopedSpaceMember): ScopedChannelGrantee {
  return {
    kind: "member",
    accountId: member.accountId,
    membershipOperationId: member.membershipOperationId,
  };
}

function roleGrantee(role: ScopedRoleSummary): ScopedChannelGrantee {
  return { kind: "role", roleId: role.roleId };
}

/** Whether naming `member` could change who reads the channel: never the owner or an Admin, who read every channel anyway. */
function grantableMember(member: ScopedSpaceMember): boolean {
  return !member.isOwner && !member.isAdmin;
}

/**
 * The members and roles a new private or announcement channel's picker
 * offers: every role, then every member but the local account -- whose own
 * read-write grant the creation always authors -- the owner and the Admins.
 */
export function scopedCreationGranteeOptions(
  members: readonly ScopedSpaceMember[],
  roles: readonly ScopedRoleSummary[],
): ScopedChannelGrantee[] {
  return [
    ...roles.map(roleGrantee),
    ...members.filter((member) => !member.isLocal && grantableMember(member)).map(memberGrantee),
  ];
}

/** The access choice `kind` states with the members and roles `chosen` names. */
export function scopedChannelAccessChoice(
  kind: ScopedChannelAccessKind,
  chosen: readonly ScopedChannelGrantee[],
): ScopedChannelAccessChoice {
  switch (kind) {
    case "open":
      return { kind: "open" };
    case "private":
      return { kind: "private", grantees: chosen };
    case "announcement":
      return { kind: "announcement", writers: chosen };
  }
}

/** Whether a live grant names `grantee` as it stands now: a member grant only while it names the member's current membership incarnation. */
function granted(grants: readonly ScopedChannelAccessGrant[], grantee: ScopedChannelGrantee): boolean {
  return grants.some((grant) => {
    const named = grant.grantee;
    switch (grantee.kind) {
      case "member":
        return (
          named.kind === "member" &&
          named.accountId === grantee.accountId &&
          named.membershipOperationId === grantee.membershipOperationId
        );
      case "role":
        return named.kind === "role" && named.roleId === grantee.roleId;
      case "everyone":
        return named.kind === "everyone";
    }
  });
}

/**
 * Who the access section's add form offers: everyone, every role and every
 * current member but the owner and the Admins, each only while no live grant
 * names it -- the backend grants a grantee once, whatever the mode.
 */
export function scopedGrantableOptions(
  grants: readonly ScopedChannelAccessGrant[],
  members: readonly ScopedSpaceMember[],
  roles: readonly ScopedRoleSummary[],
): ScopedChannelGrantee[] {
  const candidates: ScopedChannelGrantee[] = [
    { kind: "everyone" },
    ...roles.map(roleGrantee),
    ...members.filter(grantableMember).map(memberGrantee),
  ];
  return candidates.filter((candidate) => !granted(grants, candidate));
}

const GRANTEE_ORDER: Record<ScopedChannelGrantee["kind"], number> = {
  everyone: 0,
  role: 1,
  member: 2,
};

/** The access list in display order: the grant to everyone first, then roles, then members, each kind in the backend's own order. */
export function orderedScopedChannelGrants(
  grants: readonly ScopedChannelAccessGrant[],
): ScopedChannelAccessGrant[] {
  return grants
    .map((grant, index) => ({ grant, index }))
    .sort(
      (a, b) =>
        GRANTEE_ORDER[a.grant.grantee.kind] - GRANTEE_ORDER[b.grant.grantee.kind] ||
        a.index - b.index,
    )
    .map(({ grant }) => grant);
}

/** Whether `grants` leaves the channel private: no grant to everyone among them. */
export function scopedChannelGrantsPrivate(grants: readonly ScopedChannelAccessGrant[]): boolean {
  return !grants.some((grant) => grant.grantee.kind === "everyone");
}

/** The catalog strings a grantee's name needs (`scopedSpaces` in both catalogs). */
export interface ScopedGranteeNameText {
  granteeEveryone: string;
  granteeDeletedRole: string;
  granteeYou(name: string): string;
}

/**
 * `grantee`'s display name: "Everyone", a role's name, or a member named as
 * every Space view names a person (`scopedAuthor`); the local account by its
 * profile name, else its id prefix, marked as the reader's.
 */
export function scopedGranteeName(
  grantee: ScopedChannelGrantee,
  members: readonly ScopedSpaceMember[],
  roles: readonly ScopedRoleSummary[],
  text: ScopedGranteeNameText,
  naming: ScopedAuthorNaming,
): string {
  switch (grantee.kind) {
    case "everyone":
      return text.granteeEveryone;
    case "role":
      return roles.find((role) => role.roleId === grantee.roleId)?.name ?? text.granteeDeletedRole;
    case "member": {
      const local = members.some((member) => member.isLocal && member.accountId === grantee.accountId);
      if (!local) return scopedAuthor(grantee.accountId, naming).name;
      const own = naming.localName?.trim() ?? "";
      return text.granteeYou(own.length > 0 ? own : scopedAccountIdPrefix(grantee.accountId));
    }
  }
}
