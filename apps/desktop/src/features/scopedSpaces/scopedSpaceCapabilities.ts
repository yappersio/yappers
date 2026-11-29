// What the local account may do in one Space (test round 1, T29c), decided
// from the permissions the backend states for it and from nothing else: the
// owner and every Admin hold all of them, anyone else the Space's defaults
// united with their roles'. The UI used to key several of these on being the
// owner, which kept an Admin, or a member holding only `manage_channels`,
// away from things the backend lets them do. Pure, so every surface asks the
// same question and the rule is testable without rendering.

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";

export interface ScopedSpaceCapabilities {
  /** Categories, channel moves and drag and drop, creating, editing and deleting channels (`manage_channels`). */
  manageChannels: boolean;
  /** The Space's name and icon, who may join and the history setting (`manage_space`). */
  manageSpace: boolean;
  /** Inviting people, and the join requests (`invite`). */
  invite: boolean;
  /** Roles (`manage_roles`). */
  manageRoles: boolean;
  /** The Space's sound pack (`manage_sounds`). */
  manageSounds: boolean;
  /** The word filter and its review queue (`moderate_messages`, test round 1, T34b). */
  moderateMessages: boolean;
  /** Read held governance/tombstones with any moderation permission. */
  moderationLog: boolean;
  /** Only the owner deletes a Space; the backend refuses everyone else. */
  deleteSpace: boolean;
}

const NONE: ScopedSpaceCapabilities = {
  manageChannels: false,
  manageSpace: false,
  invite: false,
  manageRoles: false,
  manageSounds: false,
  moderateMessages: false,
  moderationLog: false,
  deleteSpace: false,
};

/**
 * The permissions that write a Space's governance. While a Space holds governance this build cannot
 * apply (`updateRequired`, P-FORWARD-COMPAT slice 4), the backend refuses them, so the UI offers none.
 */
const MANAGEMENT_PERMISSIONS: ReadonlySet<ScopedPermission> = new Set<ScopedPermission>([
  "ban",
  "edit_info",
  "invite",
  "kick",
  "manage_channels",
  "manage_roles",
  "manage_sounds",
  "manage_space",
  "moderate_members",
  "moderate_messages",
  "unban",
]);

type CapabilitySource = {
  isOwner: boolean;
  permissions: readonly ScopedPermission[];
  updateRequired?: boolean;
};

/** The permissions the UI acts on in `space`: none of the management ones while it needs an update. */
export function usableScopedPermissions(space: CapabilitySource | null): readonly ScopedPermission[] {
  if (space === null) return [];
  if (space.updateRequired !== true) return space.permissions;
  return space.permissions.filter((permission) => !MANAGEMENT_PERMISSIONS.has(permission));
}

/** The capabilities `space` (a Space summary) gives the local account; none while the Space is unknown. */
export function scopedSpaceCapabilities(space: CapabilitySource | null): ScopedSpaceCapabilities {
  if (space === null) return NONE;
  const permissions = usableScopedPermissions(space);
  const held = (permission: ScopedPermission) => permissions.includes(permission);
  return {
    manageChannels: held("manage_channels"),
    manageSpace: held("manage_space"),
    invite: held("invite"),
    manageRoles: held("manage_roles"),
    manageSounds: held("manage_sounds"),
    moderateMessages: held("moderate_messages"),
    moderationLog: (["delete_others_messages", "kick", "ban", "unban", "moderate_messages", "moderate_members"] as const).some(held),
    deleteSpace: space.isOwner && space.updateRequired !== true,
  };
}

/** Whether the local account may set a Yapp in a Space's app room (`install_app`). */
export function scopedMayInstallApps(space: CapabilitySource | null): boolean {
  return usableScopedPermissions(space).includes("install_app");
}

/**
 * Whether the local account may mirror `space` on this device: its owner, or a holder of
 * `manage_space` or `mirror_space` (an Admin holds both). Mirroring writes no governance, so a
 * Space that needs an update keeps it. The mirror switch shows only then; the backend refuses
 * anyone else (`scoped_mirror_not_permitted`).
 */
export function scopedMayMirror(space: CapabilitySource | null): boolean {
  if (space === null) return false;
  return space.isOwner || space.permissions.includes("manage_space") || space.permissions.includes("mirror_space");
}
