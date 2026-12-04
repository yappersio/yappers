import { BridgeValidationError } from "./commandErrors";
// Shared runtime-validation primitives for the scoped-protocol bridge
// modules (ADR 0055 plan slice S7b2a).
//
// `backend.ts` keeps its own `record`/`array`/`exactKeys` private to that
// module (not exported), so these are a small, independent copy in the same
// strict style rather than an import of a private helper -- plus the
// scoped-specific primitives every scoped DTO needs: a 64-char lowercase-hex
// id (`encode_id`'s own wire encoding in `src-tauri/src/state.rs`, matching
// `decode_hex_32` in `state/scoped_spaces.rs`) and an opaque lowercase-hex
// cursor (`ScopedMessageCursor`/`ScopedMessageSearchCursor` in
// `crates/hub-app/src/scoped_room`, always handed back to the backend
// unchanged).
//
export { commandErrorCode } from "./commandErrors";
export type { BackendCommandError } from "./backend";

/**
 * Every stable error code a scoped command's own `ScopedErrorKind` can
 * produce (`src-tauri/src/state/scoped_spaces.rs`). Attachment-selection and
 * device-unlock failures still surface the broader legacy codes
 * `commandErrorCode` already returns as a plain `string` (see each scoped
 * command's own Rust doc comment for which ones apply) -- this closed list
 * narrows the scoped-specific bucket, it does not replace `commandErrorCode`.
 */
export type ScopedErrorCode =
  | "scoped_invalid_input"
  | "scoped_not_member"
  | "scoped_not_a_group"
  | "scoped_no_channel_access"
  | "scoped_no_stream_access"
  | "scoped_not_found"
  | "scoped_rejected"
  | "scoped_space_full"
  | "scoped_join_requests_full"
  | "scoped_network_unavailable"
  | "scoped_storage_unavailable"
  | "scoped_audio_unavailable"
  | "scoped_attachment_not_downloaded"
  | "scoped_attachment_preview_too_large"
  | "scoped_attachment_content_unavailable"
  | "scoped_attachment_no_connected_peer"
  | "scoped_attachment_peers_refused"
  | "scoped_attachment_transfers_failed"
  | "peer_needs_update"
  | "scoped_word_filter_blocked"
  | "scoped_change_too_large"
  | "scoped_voice_call_full"
  | "scoped_voice_call_full_capacity"
  | "scoped_voice_call_needs_update"
  | "scoped_keys_need_update"
  | "scoped_onboarding_self_role_too_wide"
  | "scoped_channel_creation_rate"
  | "scoped_clock_behind"
  | "scoped_link_needs_newer_app"
  | "scoped_send_paced"
  | "scoped_newcomer_probation"
  | "scoped_attachment_newcomer_held"
  | "scoped_mirror_not_permitted"
  | "scoped_space_locked_down"
  | "scoped_timed_out"
  | "scoped_report_target_staff"
  | "scoped_busy"
  | "scoped_internal";

export function record(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value as Record<string, unknown>;
}

export function array(value: unknown, context: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value;
}

export function exactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
  context: string,
): void {
  if (
    Object.keys(value).length !== keys.length ||
    keys.some((key) => !Object.prototype.hasOwnProperty.call(value, key))
  ) {
    throw new BridgeValidationError(`${context} shape is invalid`);
  }
}

/** A voice participation's join id: 16 bytes, lowercase hex. */
export function assertVoiceJoinId(value: unknown): asserts value is string {
  if (typeof value !== "string" || !/^[a-f0-9]{32}$/u.test(value)) {
    throw new BridgeValidationError("Invalid voice join id");
  }
}

const SCOPED_ID_PATTERN = /^[0-9a-f]{64}$/u;

/**
 * A 32-byte scoped id -- Space, channel, operation, account, or category --
 * encoded the way `encode_id` writes every id: lowercase hex, no
 * separators, no `0x` prefix. Unlike legacy's own `assertAuthorityId`, an
 * all-zero id is not rejected here: `decode_hex_32` in
 * `state/scoped_spaces.rs` places no such restriction on any scoped id type,
 * so rejecting it would be a stricter check than the wire contract itself.
 */
export function assertScopedId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !SCOPED_ID_PATTERN.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** A native 16-byte delivery or friend-request id. */
export function assertShortId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !/^[0-9a-f]{32}$/.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

export function assertOptionalScopedId(
  value: unknown,
  field: string,
): asserts value is string | null {
  if (value !== null) assertScopedId(value, field);
}

/**
 * The accounts a mention picker picked for one message (P-PRESENCE-SCALE D4):
 * at most eight account ids. A text send and an attachment send check them alike.
 */
export function assertScopedMentions(mentions: readonly string[]): void {
  if (mentions.length > 8) throw new BridgeValidationError("mentions is invalid");
  for (const accountId of mentions) assertScopedId(accountId, "mentions");
}

const SCOPED_CURSOR_PATTERN = /^[0-9a-f]+$/u;

/**
 * An opaque message or search cursor (`ScopedMessageCursor`/
 * `ScopedMessageSearchCursor` in `crates/hub-app/src/scoped_room`), handed
 * back to the backend byte for byte as the next request's `before`/`cursor`.
 * Only its wire shape -- non-empty, even-length lowercase hex -- is checked;
 * its internal byte layout (40 bytes for a message cursor, 136 for a search
 * cursor today) is a backend implementation detail this bridge never
 * decodes or hardcodes, matching the brief's own "cursors are opaque hex
 * strings".
 */
export function assertScopedCursor(value: unknown, field: string): asserts value is string {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.length % 2 !== 0 ||
    !SCOPED_CURSOR_PATTERN.test(value)
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

export function assertOptionalScopedCursor(
  value: unknown,
  field: string,
): asserts value is string | null {
  if (value !== null) assertScopedCursor(value, field);
}

export function assertBoolean(value: unknown, field: string): asserts value is boolean {
  if (typeof value !== "boolean") throw new BridgeValidationError(`${field} is invalid`);
}

export const U16_MAX = 65_535;
export const U32_MAX = 4_294_967_295;

/**
 * A non-negative integer already known to fit a JS `number` losslessly:
 * every scoped DTO's own `u16`/`u32` field (pixel dimensions, counts,
 * generations), and its `u64` fields too -- none of the three
 * `state/scoped_*.rs` files carries a `#[serde(serialize_with = ...)]` on
 * any field, unlike some legacy DTOs' own decimal-string convention for
 * `u64`, so every scoped `u64` (`createdAtMs`, `ciphertextBytes`,
 * `plaintextBytes`, `requestedAtMs`, `fileBytes`) serializes as a plain JSON
 * number via `serde_json`'s own default. `maxValue` defaults to
 * `Number.MAX_SAFE_INTEGER` for a `u64` field; callers with a narrower bound
 * (`u16`/`u32`) pass `U16_MAX`/`U32_MAX` explicitly.
 */
export function assertSafeCount(
  value: unknown,
  field: string,
  maxValue: number = Number.MAX_SAFE_INTEGER,
): asserts value is number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > maxValue) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** A device generation: a nonzero `u32`. */
export function assertGeneration(value: unknown, field: string): asserts value is number {
  assertSafeCount(value, field, U32_MAX);
  if (value === 0) throw new BridgeValidationError(`${field} is invalid`);
}

export function assertClosedValue<Value extends string>(
  value: unknown,
  allowed: readonly Value[],
  field: string,
): asserts value is Value {
  if (typeof value !== "string" || !(allowed as readonly string[]).includes(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/**
 * Every assignable Space permission (`RoomPermissions` in
 * `crates/hub-core/src/room_permissions.rs`, ADR 0055 owner decision 30) by
 * the stable snake_case name it crosses the bridge under, in ascending name
 * order: `state/scoped_roles.rs`'s own `SCOPED_PERMISSION_NAMES`, and the
 * order every permission list crosses the bridge in, both ways (ADR 0055
 * plan slice S36b). A permission mask never crosses as its raw bits. Shared
 * here, like `ScopedOperationResponse` below, because both
 * `scopedSpacesBridge.ts` (a Space summary's own permissions) and
 * `scopedRolesBridge.ts` (a role's) read one.
 */
export const SCOPED_PERMISSIONS = [
  "add_reactions",
  "attach_files",
  "ban",
  "create_threads",
  "delete_others_messages",
  "edit_info",
  "install_app",
  "invite",
  "join_voice",
  "kick",
  "manage_channels",
  "manage_expressions",
  "manage_roles",
  "manage_sounds",
  "manage_space",
  "manage_threads",
  "mirror_space",
  "moderate_members",
  "moderate_messages",
  "pin_messages",
  "send_in_threads",
  "send_message",
  "speak",
  "stream",
  "unban",
  "use_soundboard",
  "view_channel",
] as const;

export type ScopedPermission = (typeof SCOPED_PERMISSIONS)[number];

/** A permission list as the backend writes one: names from the closed `SCOPED_PERMISSIONS` union only, in strictly ascending order, so none twice. */
export function parseScopedPermissionList(value: unknown, field: string): ScopedPermission[] {
  const permissions: ScopedPermission[] = [];
  for (const name of array(value, field)) {
    assertClosedValue(name, SCOPED_PERMISSIONS, field);
    const previous = permissions.at(-1);
    if (previous !== undefined && previous >= name) {
      throw new BridgeValidationError(`${field} is invalid`);
    }
    permissions.push(name);
  }
  return permissions;
}

/**
 * How an account may use a channel (`RoomChannelAccessMode` in
 * `crates/hub-core/src/room_scoped_control.rs`, ADR 0055 owner decision 32)
 * by the name it crosses the bridge under (`state/scoped_channel_access.rs`,
 * ADR 0055 plan slice S36c). Shared here, like `SCOPED_PERMISSIONS`, because
 * both `scopedSpacesBridge.ts` (a channel summary's own mode) and
 * `scopedChannelAccessBridge.ts` (a grant's) read one.
 */
export const SCOPED_CHANNEL_MODES = ["read_write", "read_only"] as const;

export type ScopedChannelMode = (typeof SCOPED_CHANNEL_MODES)[number];

/**
 * Who a channel access grant reaches (`RoomChannelAccessGrantee`, ADR 0055
 * plan slice S36c): one member under its current membership incarnation (its
 * member row's own `membershipOperationId`), every holder of a role, or every
 * member. Shared here because both `scopedSpacesBridge.ts` (a new channel's
 * access choice) and `scopedChannelAccessBridge.ts` (a grant) send one.
 */
export type ScopedChannelGrantee =
  | { kind: "member"; accountId: string; membershipOperationId: string }
  | { kind: "role"; roleId: string }
  | { kind: "everyone" };

/** A grantee as the backend writes one: exactly its kind's own keys, every id a scoped id. */
export function parseScopedChannelGrantee(value: unknown, field: string): ScopedChannelGrantee {
  const grantee = record(value, field);
  switch (grantee.kind) {
    case "member":
      exactKeys(grantee, ["kind", "accountId", "membershipOperationId"], field);
      assertScopedId(grantee.accountId, "accountId");
      assertScopedId(grantee.membershipOperationId, "membershipOperationId");
      return {
        kind: "member",
        accountId: grantee.accountId,
        membershipOperationId: grantee.membershipOperationId,
      };
    case "role":
      exactKeys(grantee, ["kind", "roleId"], field);
      assertScopedId(grantee.roleId, "roleId");
      return { kind: "role", roleId: grantee.roleId };
    case "everyone":
      exactKeys(grantee, ["kind"], field);
      return { kind: "everyone" };
    default:
      throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** `grantee` as the backend takes one: checked, and copied down to its kind's own keys. */
export function scopedChannelGranteeArgument(
  grantee: ScopedChannelGrantee,
  field: string,
): ScopedChannelGrantee {
  return parseScopedChannelGrantee({ ...grantee }, field);
}

export function assertNonEmptyString(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || value.length === 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/**
 * A `string | null` field with no other shape constraint -- for a value
 * such as a join request's `displayName` (`Option<String>` in
 * `crates/hub-app/src/scoped_room/join_request.rs`, stored and returned
 * without normalizing an empty string to `None`, unlike a message's own
 * text field), where the wire contract gives no reason to reject an empty
 * string the way `assertNonEmptyString` does.
 */
export function assertOptionalString(
  value: unknown,
  field: string,
): asserts value is string | null {
  if (value !== null && typeof value !== "string") {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/** `ROOM_ICON_ID_BYTES` (`crates/hub-core/src/limits.rs`): the bound on an icon id, a role's badge or a channel's icon (test round 1, T10). */
export const SCOPED_ICON_ID_MAX_BYTES = 48;

const ICON_ID_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/u;

/**
 * Whether `value` is an icon id the protocol admits (`RoomIconId` in
 * `crates/hub-core/src/room_scoped_control.rs`): kebab-case ASCII -- words of
 * lowercase letters and digits joined by single hyphens -- of 1 to
 * `SCOPED_ICON_ID_MAX_BYTES` bytes. It names an icon of the app's built-in set.
 */
export function isScopedIconId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= SCOPED_ICON_ID_MAX_BYTES &&
    ICON_ID_PATTERN.test(value)
  );
}

export function assertOptionalScopedIconId(
  value: unknown,
  field: string,
): asserts value is string | null {
  if (value !== null && !isScopedIconId(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

const LINK_TEXT_BODY_PATTERN = /^[A-Za-z0-9_-]+$/u;

/**
 * A prefixed, base64url-encoded link's rough client-side shape: exact
 * prefix, bounded length, and the base64url charset for everything after
 * it. Mirrors `backend.ts`'s own `assertSpaceJoinLink` precedent -- a cheap
 * filter, not a full decode; the backend's own parser
 * (`ScopedInviteLink::parse`/`ScopedJoinLink::parse` in
 * `crates/hub-app/src/scoped_invite_link.rs`/`scoped_join_link.rs`) verifies
 * the version byte, checksum, and every other invariant.
 */
export function assertPrefixedLinkText(
  value: unknown,
  prefix: string,
  maxChars: number,
  field: string,
): asserts value is string {
  if (
    typeof value !== "string" ||
    value.length > maxChars ||
    !value.startsWith(prefix) ||
    !LINK_TEXT_BODY_PATTERN.test(value.slice(prefix.length))
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

/**
 * `ScopedOperationResponse` (`src-tauri/src/state/scoped_space_settings.rs`):
 * shared by every scoped mutation whose only interesting result is the
 * operation id it authored -- `scoped_rename_category`,
 * `scoped_archive_category`, `scoped_move_channel`, `scoped_set_space_avatar`,
 * `scoped_clear_space_avatar`, `scoped_set_join_policy`, (ADR 0055 plan
 * slice S36a) `scoped_kick_member`, `scoped_ban_member`,
 * `scoped_unban_member` and `scoped_leave_space`, and (ADR 0055 plan slice
 * S36b) `scoped_update_role`, `scoped_delete_role`, `scoped_assign_role` and
 * `scoped_appoint_admin`, and (ADR 0055 plan slice S36c)
 * `scoped_grant_channel_access` and `scoped_revoke_channel_access`, and (ADR
 * 0055 plan slice S42d) `scoped_set_reaction` and `scoped_pin_message` --
 * across this bridge's
 * `scopedCategoriesBridge.ts`/`scopedAvatarBridge.ts`/`scopedJoinBridge.ts`/
 * `scopedModerationBridge.ts`/`scopedRolesBridge.ts`/
 * `scopedChannelAccessBridge.ts`/`scopedMessagesBridge.ts`. Defined once here
 * rather than in any one of them so none of those sibling modules has to
 * import a type from another.
 */
export interface ScopedOperationResponse {
  operationId: string;
}

export function parseScopedOperationResponse(value: unknown): ScopedOperationResponse {
  const response = record(value, "Scoped operation response");
  exactKeys(response, ["operationId"], "Scoped operation response");
  assertScopedId(response.operationId, "operationId");
  return { operationId: response.operationId };
}

/**
 * `ScopedOperationsResponse` (`src-tauri/src/state/scoped_roles.rs`): the
 * operation ids of a write that ends several standings at once -- an
 * unassignment's or an Admin removal's (`scopedRolesBridge.ts`), one per
 * assignment or appointment of the subject it ended, and an unpin's
 * (`scopedMessagesBridge.ts`), one per live pin of the message -- in the
 * order they were authored, so never empty.
 */
export interface ScopedOperationsResponse {
  operationIds: string[];
}

export function parseScopedOperationsResponse(value: unknown): ScopedOperationsResponse {
  const response = record(value, "Scoped operations response");
  exactKeys(response, ["operationIds"], "Scoped operations response");
  const operationIds = array(response.operationIds, "Scoped operations response operationIds").map(
    (operationId) => {
      assertScopedId(operationId, "operationId");
      return operationId;
    },
  );
  if (operationIds.length === 0) {
    throw new BridgeValidationError("Scoped operations response operationIds is invalid");
  }
  return { operationIds };
}
