import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: a channel's permission overrides (7f,
// P-ROLE-PERMISSIONS-2). Mirrors the two `scoped_*` Tauri commands registered
// from `src-tauri/src/scoped_channel_permission_commands.rs` whose own state
// methods live in `src-tauri/src/state/scoped_channel_permissions.rs`:
// `scoped_channel_permissions` and `scoped_set_channel_permission_override`, and the category
// layer a channel inherits while it is synced with its category (`scoped_category_permissions`,
// `scoped_set_category_permission_override`, `scoped_sync_channel_permissions`).
//
// What a member may do in one channel is its Space permissions adjusted by the
// channel's overrides: the Space's Everyone mask, then the channel's override
// of everyone, then those of the member's roles. Only seven permissions are
// overridden per channel (`SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS`); the owner
// and the Admins hold every permission in every channel whatever an override
// says. The read states the local account's own effective permissions of the
// channel (`permissions`), the Space's Everyone mask (`everyone`) and the
// channel's overrides; an override states one target's whole layer, so
// writing both lists empty clears it (the read still lists it, empty).
//
// An override's target crosses as `ScopedPermissionTarget` -- everyone or a
// role -- and its allow and deny lists as permission names (`ScopedPermission`),
// never as a mask: every list this sends is canonical (closed union, none
// twice, ascending) and every list it reads must be too. Every refusal is one
// of the closed `ScopedErrorCode`s: `scoped_rejected` for one the Space's
// rules decide (no `manage_roles`, a permission the local account does not
// hold in the channel), `scoped_not_found` for a role that does not stand,
// `scoped_not_member` for a local account that is no member,
// `scoped_no_channel_access` for an account that does not read the channel,
// and `scoped_invalid_input` for input the backend's own parsers refuse.
//
// Every response is flat and carries no room revision -- the scoped protocol
// has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import { canonicalScopedPermissions } from "./scopedRolesBridge";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedPermissionList,
  record,
  type ScopedOperationResponse,
  type ScopedPermission,
} from "./scopedValidation";

export type { ScopedOperationResponse, ScopedPermission };

/** The permissions a channel overrides (`RoomPermissions::CHANNEL_OVERRIDABLE`), in the role editor's display order. */
export const SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS = [
  "add_reactions",
  "attach_files",
  "create_threads",
  "manage_threads",
  "pin_messages",
  "send_in_threads",
  "stream",
] as const satisfies readonly ScopedPermission[];

export type ScopedChannelOverridablePermission =
  (typeof SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS)[number];

/** Whom an override reaches: every member, or every holder of one role. */
export type ScopedPermissionTarget = { kind: "everyone" } | { kind: "role"; roleId: string };

export interface ScopedChannelPermissionOverride {
  target: ScopedPermissionTarget;
  /** Ascending. Granted to the target in this channel. */
  allow: ScopedPermission[];
  /** Ascending. Taken from the target in this channel. */
  deny: ScopedPermission[];
}

export interface ScopedChannelPermissions {
  /** What the local account may do in the channel, ascending. */
  permissions: ScopedPermission[];
  /** The Space's Everyone mask, ascending. */
  everyone: ScopedPermission[];
  /**
   * The channel's EFFECTIVE overrides, one per target; a cleared one has both lists empty. A
   * synced channel states its category's.
   */
  overrides: ScopedChannelPermissionOverride[];
  /** Whether the channel follows the live category it sits in (`source.categoryId === categoryId`). */
  synced: boolean;
  /** The live category the channel sits in; `null` while it is uncategorised. */
  categoryId: string | null;
  /**
   * The category whose overrides apply, wherever the channel sits: it may be another category, or
   * a deleted one (`archived`). `null` while the channel keeps overrides of its own.
   */
  source: ScopedChannelPermissionsSource | null;
}

export interface ScopedChannelPermissionsSource {
  categoryId: string;
  name: string;
  archived: boolean;
}

/** A category's permissions: the same layers as a channel's, which its synced channels inherit. */
export interface ScopedCategoryPermissions {
  /** The local account's Space-level permissions, ascending. */
  permissions: ScopedPermission[];
  /** The Space's Everyone mask, ascending. */
  everyone: ScopedPermission[];
  /** The category's overrides, one per target; a cleared one has both lists empty. */
  overrides: ScopedChannelPermissionOverride[];
}

/** A target as the backend writes one: exactly its kind's own keys. */
export function parseScopedPermissionTarget(value: unknown, field: string): ScopedPermissionTarget {
  const target = record(value, field);
  switch (target.kind) {
    case "everyone":
      exactKeys(target, ["kind"], field);
      return { kind: "everyone" };
    case "role":
      exactKeys(target, ["kind", "roleId"], field);
      assertScopedId(target.roleId, "roleId");
      return { kind: "role", roleId: target.roleId };
    default:
      throw new BridgeValidationError(`${field} is invalid`);
  }
}

function parseScopedChannelPermissionOverride(value: unknown): ScopedChannelPermissionOverride {
  const layer = record(value, "Scoped channel permission override");
  exactKeys(layer, ["target", "allow", "deny"], "Scoped channel permission override");
  return {
    target: parseScopedPermissionTarget(layer.target, "Scoped channel permission override target"),
    allow: parseScopedPermissionList(layer.allow, "Scoped channel permission override allow"),
    deny: parseScopedPermissionList(layer.deny, "Scoped channel permission override deny"),
  };
}

function parseScopedChannelPermissions(value: unknown): ScopedChannelPermissions {
  const response = record(value, "Scoped channel permissions response");
  exactKeys(
    response,
    ["permissions", "everyone", "overrides", "synced", "categoryId", "source"],
    "Scoped channel permissions response",
  );
  assertBoolean(response.synced, "Scoped channel permissions synced");
  if (response.categoryId !== null) assertScopedId(response.categoryId, "categoryId");
  const source = parseScopedChannelPermissionsSource(response.source);
  return {
    permissions: parseScopedPermissionList(
      response.permissions,
      "Scoped channel permissions permissions",
    ),
    everyone: parseScopedPermissionList(response.everyone, "Scoped channel permissions everyone"),
    overrides: array(response.overrides, "Scoped channel permissions overrides").map(
      parseScopedChannelPermissionOverride,
    ),
    synced: response.synced,
    categoryId: response.categoryId,
    source,
  };
}

function parseScopedChannelPermissionsSource(value: unknown): ScopedChannelPermissionsSource | null {
  if (value === null) return null;
  const source = record(value, "Scoped channel permissions source");
  exactKeys(source, ["categoryId", "name", "archived"], "Scoped channel permissions source");
  assertScopedId(source.categoryId, "categoryId");
  assertNonEmptyString(source.name, "Scoped channel permissions source name");
  assertBoolean(source.archived, "Scoped channel permissions source archived");
  return { categoryId: source.categoryId, name: source.name, archived: source.archived };
}

function parseScopedCategoryPermissions(value: unknown): ScopedCategoryPermissions {
  const response = record(value, "Scoped category permissions response");
  exactKeys(
    response,
    ["permissions", "everyone", "overrides"],
    "Scoped category permissions response",
  );
  return {
    permissions: parseScopedPermissionList(
      response.permissions,
      "Scoped category permissions permissions",
    ),
    everyone: parseScopedPermissionList(response.everyone, "Scoped category permissions everyone"),
    overrides: array(response.overrides, "Scoped category permissions overrides").map(
      parseScopedChannelPermissionOverride,
    ),
  };
}

/** Needs a Space member that reads the channel; signs nothing. */
export async function scopedChannelPermissions(
  spaceId: string,
  channelId: string,
): Promise<ScopedChannelPermissions> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_channel_permissions", { spaceId, channelId }).then(
    parseScopedChannelPermissions,
  );
}

/** `permissions` as the backend takes an override's list: channel-overridable names only, none twice, ascending. */
function overrideListArgument(
  permissions: readonly ScopedPermission[],
  field: string,
): ScopedPermission[] {
  for (const permission of permissions) {
    assertClosedValue(permission, SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS, field);
  }
  return canonicalScopedPermissions(permissions, field);
}

/**
 * Replaces `target`'s whole override of the channel with `allow` and `deny`;
 * both empty clears it. Needs `manage_roles`, access to the channel and every
 * permission named among the local account's own in it. A permission is in at
 * most one list.
 */
export async function scopedSetChannelPermissionOverride(
  spaceId: string,
  channelId: string,
  target: ScopedPermissionTarget,
  allow: readonly ScopedPermission[],
  deny: readonly ScopedPermission[],
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  const targetArgument = parseScopedPermissionTarget({ ...target }, "target");
  const allowArgument = overrideListArgument(allow, "allow");
  const denyArgument = overrideListArgument(deny, "deny");
  if (allowArgument.some((permission) => denyArgument.includes(permission))) {
    throw new BridgeValidationError("allow and deny overlap");
  }
  return invoke<unknown>("scoped_set_channel_permission_override", {
    spaceId,
    channelId,
    target: targetArgument,
    allow: allowArgument,
    deny: denyArgument,
  }).then(parseScopedOperationResponse);
}

/** Needs a Space member; signs nothing. */
export async function scopedCategoryPermissions(
  spaceId: string,
  categoryId: string,
): Promise<ScopedCategoryPermissions> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(categoryId, "categoryId");
  return invoke<unknown>("scoped_category_permissions", { spaceId, categoryId }).then(
    parseScopedCategoryPermissions,
  );
}

/**
 * Replaces `target`'s whole override of the category with `allow` and `deny`; both empty clears
 * it. Needs `manage_roles` and every permission named among the local account's own. Channels
 * synced with the category inherit it at once.
 */
export async function scopedSetCategoryPermissionOverride(
  spaceId: string,
  categoryId: string,
  target: ScopedPermissionTarget,
  allow: readonly ScopedPermission[],
  deny: readonly ScopedPermission[],
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(categoryId, "categoryId");
  const targetArgument = parseScopedPermissionTarget({ ...target }, "target");
  const allowArgument = overrideListArgument(allow, "allow");
  const denyArgument = overrideListArgument(deny, "deny");
  if (allowArgument.some((permission) => denyArgument.includes(permission))) {
    throw new BridgeValidationError("allow and deny overlap");
  }
  return invoke<unknown>("scoped_set_category_permission_override", {
    spaceId,
    categoryId,
    target: targetArgument,
    allow: allowArgument,
    deny: denyArgument,
  }).then(parseScopedOperationResponse);
}

/**
 * "Sync with category": the channel follows the live category it sits in now, whose rules then
 * apply to it. Needs `manage_roles`; refused for a channel in no category.
 */
export async function scopedSyncChannelPermissions(
  spaceId: string,
  channelId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_sync_channel_permissions", { spaceId, channelId }).then(
    parseScopedOperationResponse,
  );
}

/**
 * "Keep as own": a channel that follows a category keeps what applies now as overrides of its own,
 * so nothing changes for members. Needs `manage_roles`; refused (`scoped_rejected`) for a channel
 * that follows no category.
 */
export async function scopedKeepOwnChannelPermissions(
  spaceId: string,
  channelId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_keep_own_channel_permissions", { spaceId, channelId }).then(
    parseScopedOperationResponse,
  );
}
