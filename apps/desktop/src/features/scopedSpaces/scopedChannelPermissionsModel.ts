// Pure view-model helpers for a channel's permissions (7f): what the reader may
// do in the channel on screen, and the override editor's tri-state rows. No
// React, no store or bridge calls -- the same "no mocking required" precedent
// as `scopedRoleModel.ts` and `scopedChannelAccessModel.ts`.
//
// The protocol judges a pin, a reaction, an attachment and a screen share by the sender's
// permissions in the CHANNEL -- the Space's permissions adjusted by that
// channel's overrides -- so the controls ask the channel's permissions
// (`scopedChannelCapabilities`), not the Space's. The owner and the Admins hold
// every permission in every channel; the backend states that in the channel
// permissions it answers, so nothing here keys on being the owner.

import {
  SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS,
  type ScopedChannelOverridablePermission,
  type ScopedChannelPermissionOverride,
  type ScopedChannelPermissions,
  type ScopedPermission,
  type ScopedPermissionTarget,
} from "../../bridge/scopedChannelPermissionsBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { MessageCatalog } from "../../i18n/types";

/** What the reader may do in one channel, for the controls that depend on it. */
export interface ScopedChannelCapabilities {
  /** Pin and Unpin (`pin_messages`). */
  pin: boolean;
  /** The reaction picker and the reaction chips' toggles (`add_reactions`). */
  react: boolean;
  /** The composer's attach control, paste and drop of files (`attach_files`). */
  attachFiles: boolean;
  /** Go Live in a voice channel (`stream`). */
  stream: boolean;
  /** "Create thread" and "New thread"/"New post" (`create_threads`). */
  createThreads: boolean;
  /** Writing in a thread (`send_in_threads`). */
  sendInThreads: boolean;
  /** Locking and hiding threads (`manage_threads`). */
  manageThreads: boolean;
}

/**
 * The capabilities in a channel: from its permissions once the backend has
 * stated them (`channel`), else -- first load, or a read that failed -- from
 * the Space's permissions, so a control neither flickers away nor stays hidden
 * while the channel's own answer is on its way. The backend still decides.
 */
export function scopedChannelCapabilities(
  space: readonly ScopedPermission[],
  channel: ScopedChannelPermissions | null,
): ScopedChannelCapabilities {
  const held = channel === null ? space : channel.permissions;
  return {
    pin: held.includes("pin_messages"),
    react: held.includes("add_reactions"),
    attachFiles: held.includes("attach_files"),
    stream: held.includes("stream"),
    createThreads: held.includes("create_threads"),
    sendInThreads: held.includes("send_in_threads"),
    manageThreads: held.includes("manage_threads"),
  };
}

/**
 * Whether "Sync with category" would change a channel (0.0.1 test #39): it sits in a live category
 * and does not follow it already (it keeps rules of its own, or follows another or a deleted
 * category). A channel in no category has none to follow; an answer not yet read says nothing.
 */
export function scopedChannelMaySyncToCategory(
  channel: Pick<ScopedChannelPermissions, "synced" | "categoryId"> | null,
): boolean {
  return channel !== null && channel.categoryId !== null && !channel.synced;
}

/**
 * Whether a move into `toCategoryId` asks "apply the category's settings, or keep permissions"
 * (0.0.1 test #39): only a reader who manages roles, only into a different category (not the
 * uncategorised bucket, which has nothing to follow), and only when the channel does not follow
 * that category already (`sourceCategoryId`), so the answer would change something.
 */
export function scopedChannelAsksSyncAfterMove(
  manageRoles: boolean,
  fromCategoryId: string | null,
  toCategoryId: string | null,
  sourceCategoryId: string | null,
): boolean {
  return manageRoles && toCategoryId !== null && toCategoryId !== fromCategoryId && sourceCategoryId !== toCategoryId;
}

/** What a channel's permissions follow, as the settings say it. */
export type ScopedChannelStanding =
  | { kind: "own" }
  | { kind: "synced"; name: string }
  | { kind: "follows"; name: string; archived: boolean };

/** `own` without a source; `synced` while the source is the live category the channel sits in; else `follows` that other or deleted category. */
export function scopedChannelStanding(
  channel: Pick<ScopedChannelPermissions, "synced" | "source">,
): ScopedChannelStanding {
  if (channel.source === null) return { kind: "own" };
  if (channel.synced) return { kind: "synced", name: channel.source.name };
  return { kind: "follows", name: channel.source.name, archived: channel.source.archived };
}

/** How one permission stands for an override's target. */
export type ScopedPermissionChoice = "inherit" | "allow" | "deny";

export const SCOPED_PERMISSION_CHOICES: readonly ScopedPermissionChoice[] = [
  "inherit",
  "allow",
  "deny",
];

/** An override as the editor shows it: one choice per permission a channel overrides. */
export type ScopedPermissionChoices = Record<
  ScopedChannelOverridablePermission,
  ScopedPermissionChoice
>;

export const INHERIT_ALL: ScopedPermissionChoices = {
  add_reactions: "inherit",
  attach_files: "inherit",
  create_threads: "inherit",
  manage_threads: "inherit",
  pin_messages: "inherit",
  send_in_threads: "inherit",
  stream: "inherit",
};

/** The choices of `override`; a permission it names in neither list is inherited. `null` inherits all. */
export function choicesOfOverride(
  override: ScopedChannelPermissionOverride | null,
): ScopedPermissionChoices {
  const choices = { ...INHERIT_ALL };
  if (override === null) return choices;
  for (const permission of SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS) {
    if (override.allow.includes(permission)) choices[permission] = "allow";
    else if (override.deny.includes(permission)) choices[permission] = "deny";
  }
  return choices;
}

/** The lists the backend takes for `choices`, in the editor's display order. */
export function overrideOfChoices(choices: ScopedPermissionChoices): {
  allow: ScopedChannelOverridablePermission[];
  deny: ScopedChannelOverridablePermission[];
} {
  const chosen = (wanted: ScopedPermissionChoice) =>
    SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS.filter((permission) => choices[permission] === wanted);
  return { allow: chosen("allow"), deny: chosen("deny") };
}

/** Whether `choices` inherit every permission: the same as no override. */
export function choicesInheritAll(choices: ScopedPermissionChoices): boolean {
  return SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS.every(
    (permission) => choices[permission] === "inherit",
  );
}

export function sameScopedPermissionChoices(
  left: ScopedPermissionChoices,
  right: ScopedPermissionChoices,
): boolean {
  return SCOPED_CHANNEL_OVERRIDABLE_PERMISSIONS.every(
    (permission) => left[permission] === right[permission],
  );
}

export function sameScopedPermissionTarget(
  left: ScopedPermissionTarget,
  right: ScopedPermissionTarget,
): boolean {
  return left.kind === "role" && right.kind === "role"
    ? left.roleId === right.roleId
    : left.kind === right.kind;
}

/** A target as a form value: `"everyone"`, else the role's id. */
export function scopedPermissionTargetValue(target: ScopedPermissionTarget): string {
  return target.kind === "everyone" ? "everyone" : target.roleId;
}

/** The target a form value (`scopedPermissionTargetValue`) names, or `undefined` for none. */
export function scopedPermissionTargetOfValue(
  value: string,
  roles: readonly ScopedRoleSummary[],
): ScopedPermissionTarget | undefined {
  if (value === "everyone") return { kind: "everyone" };
  return roles.some((role) => role.roleId === value) ? { kind: "role", roleId: value } : undefined;
}

/** The target's display name in the rule list: "Everyone", the role's name, or a deleted role. */
export function scopedPermissionTargetName(
  target: ScopedPermissionTarget,
  roles: readonly ScopedRoleSummary[],
  text: MessageCatalog["scopedSpaces"],
): string {
  if (target.kind === "everyone") return text.granteeEveryone;
  return roles.find((role) => role.roleId === target.roleId)?.name ?? text.granteeDeletedRole;
}

/** Whether the override states anything: a cleared one is listed with both lists empty. */
export function scopedOverrideActive(override: ScopedChannelPermissionOverride): boolean {
  return override.allow.length > 0 || override.deny.length > 0;
}

/**
 * The overrides the section lists: those that state something, everyone first,
 * then roles in the Space's role order. An override of a role the list does not
 * know (deleted, or not fetched yet) is left out -- nothing could name it.
 */
export function listedScopedOverrides(
  overrides: readonly ScopedChannelPermissionOverride[],
  roles: readonly ScopedRoleSummary[],
): ScopedChannelPermissionOverride[] {
  const active = overrides.filter(scopedOverrideActive);
  const everyone = active.filter((override) => override.target.kind === "everyone");
  const byRole = roles.flatMap((role) =>
    active.filter(
      (override) => override.target.kind === "role" && override.target.roleId === role.roleId,
    ),
  );
  return [...everyone, ...byRole];
}

/** The targets the "Add rule" dialog still offers: everyone, then the roles, each with no active override yet. */
export function addableScopedTargets(
  overrides: readonly ScopedChannelPermissionOverride[],
  roles: readonly ScopedRoleSummary[],
): ScopedPermissionTarget[] {
  const taken = overrides.filter(scopedOverrideActive).map((override) => override.target);
  const targets: ScopedPermissionTarget[] = [
    { kind: "everyone" },
    ...roles.map((role): ScopedPermissionTarget => ({ kind: "role", roleId: role.roleId })),
  ];
  return targets.filter(
    (target) => !taken.some((other) => sameScopedPermissionTarget(target, other)),
  );
}

/**
 * Whether the editor lets the reader pick Allow or Deny for `permission`: the
 * backend takes an override only with permissions the author holds in the
 * channel itself, so a permission the reader lacks can only be inherited.
 */
export function scopedChoiceOffered(
  permission: ScopedChannelOverridablePermission,
  choice: ScopedPermissionChoice,
  held: readonly ScopedPermission[],
): boolean {
  return choice === "inherit" || held.includes(permission);
}
