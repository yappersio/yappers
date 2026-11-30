import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { array, assertBoolean, assertClosedValue, assertNonEmptyString, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, exactKeys, record, U16_MAX, U32_MAX } from "./scopedValidation";

export const MODERATION_LOG_ACTIONS = ["message_deleted", "member_kicked", "member_banned", "member_unbanned",
  "space_updated", "space_archived", "channel_created", "channel_updated", "channel_archived",
  "channel_access_changed", "category_created", "category_updated", "category_archived", "role_created",
  "role_updated", "role_deleted", "role_assigned", "role_unassigned", "admin_appointed", "admin_removed",
  "ownership_offered", "ownership_accepted", "ownership_offer_closed", "word_filter_changed", "member_purged", "content_pruned", "slow_mode_set",
  "new_member_wait_set", "sound_added", "sound_updated", "sound_removed", "permissions_changed",
  "loss_voided", "member_timed_out", "member_timeout_lifted", "space_locked_down", "join_guard_set",
  "onboarding_set", "onboarding_disabled"] as const;
export const MODERATION_LOG_STATUSES = ["effective", "without_effect", "held"] as const;
export const MODERATION_LOG_REASONS = ["rules_without_effect", "awaiting_evidence", "invalid_target"] as const;
export type ModerationLogAction = (typeof MODERATION_LOG_ACTIONS)[number];
/** A row's action: one this build knows, or `unknown` for a newer build's, drawn as a generic change. */
export type ModerationLogRowAction = ModerationLogAction | "unknown";
export type ModerationLogStatus = (typeof MODERATION_LOG_STATUSES)[number];
export type ModerationLogReason = (typeof MODERATION_LOG_REASONS)[number];
export interface ModerationLogBinding {
  accountId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  spaceId: string;
}
export interface ModerationLogRow {
  operationId: string;
  /** Signed author-supplied time, not server receipt or a trusted wall clock. */
  createdAtMs: number;
  actorAccountId: string;
  actorDisplayName: string | null;
  action: ModerationLogRowAction;
  status: ModerationLogStatus;
  reason: ModerationLogReason | null;
  targetAccountId: string | null;
  channelId: string | null;
  targetOperationId: string | null;
  roleId: string | null;
  /** When a timeout ends (`member_timed_out`); `null` for every other action. */
  untilMs: number | null;
  /** The join rate a `join_guard_set` set: joins per `joinPerMinutes` minutes; `null` for every other action, and 0 when it set none. */
  joinMax: number | null;
  joinPerMinutes: number | null;
  /** The local account, the Space's owner, may void this loss (ADR 0066). */
  voidable: boolean;
  /** This device first received the record after it already held a later
   *  loss of its author's standing (ADR 0066 key custody); local only. */
  arrivedAfterRemoval: boolean;
}
export interface ModerationLogPage extends ModerationLogBinding {
  capturedAtMs: number;
  rows: ModerationLogRow[];
  partial: boolean;
  nextCursor: string | null;
}

function cursor(value: unknown): asserts value is string | null {
  assertOptionalString(value, "Moderation cursor");
  if (value !== null && (value.length === 0 || new TextEncoder().encode(value).length > 2048)) {
    throw new BridgeValidationError("Moderation cursor is invalid");
  }
}
function binding(value: ModerationLogBinding) {
  assertScopedId(value.accountId, "Moderation account");
  assertScopedId(value.localDeviceId, "Moderation device");
  assertScopedId(value.spaceId, "Moderation Space");
  assertSafeCount(value.localDeviceGeneration, "Moderation device generation", U32_MAX);
  if (value.localDeviceGeneration === 0) throw new BridgeValidationError("Moderation generation is zero");
}
function row(value: unknown): ModerationLogRow {
  const item = record(value, "Moderation row");
  exactKeys(item, ["operationId", "createdAtMs", "actorAccountId", "actorDisplayName", "action", "status",
    "reason", "targetAccountId", "channelId", "targetOperationId", "roleId", "untilMs", "joinMax", "joinPerMinutes",
    "voidable", "arrivedAfterRemoval"], "Moderation row");
  assertScopedId(item.operationId, "Moderation operation");
  assertScopedId(item.actorAccountId, "Moderation actor");
  assertOptionalString(item.actorDisplayName, "Moderation actor name");
  if (item.actorDisplayName !== null && [...item.actorDisplayName].length > 128) throw new BridgeValidationError("Moderation name too long");
  assertSafeCount(item.createdAtMs, "Moderation author time");
  assertNonEmptyString(item.action, "Moderation action");
  const action: ModerationLogRowAction =
    (MODERATION_LOG_ACTIONS as readonly string[]).includes(item.action) ? (item.action as ModerationLogAction) : "unknown";
  assertClosedValue(item.status, MODERATION_LOG_STATUSES, "Moderation status");
  if (item.reason !== null) assertClosedValue(item.reason, MODERATION_LOG_REASONS, "Moderation reason");
  assertOptionalScopedId(item.targetAccountId, "Moderation target account");
  assertOptionalScopedId(item.channelId, "Moderation channel");
  assertOptionalScopedId(item.targetOperationId, "Moderation target operation");
  assertOptionalScopedId(item.roleId, "Moderation role");
  if (item.untilMs !== null) assertSafeCount(item.untilMs, "Moderation timeout end");
  if (item.joinMax !== null) assertSafeCount(item.joinMax, "Moderation join max", U16_MAX);
  if (item.joinPerMinutes !== null) assertSafeCount(item.joinPerMinutes, "Moderation join minutes", U16_MAX);
  assertBoolean(item.voidable, "Moderation voidable");
  assertBoolean(item.arrivedAfterRemoval, "Moderation arrived after removal");
  return { operationId: item.operationId, createdAtMs: item.createdAtMs, actorAccountId: item.actorAccountId,
    actorDisplayName: item.actorDisplayName, action, status: item.status, reason: item.reason,
    targetAccountId: item.targetAccountId, channelId: item.channelId, targetOperationId: item.targetOperationId,
    roleId: item.roleId, untilMs: item.untilMs, joinMax: item.joinMax, joinPerMinutes: item.joinPerMinutes,
    voidable: item.voidable, arrivedAfterRemoval: item.arrivedAfterRemoval };
}
export function parseModerationLogPage(value: unknown, expected: ModerationLogBinding): ModerationLogPage {
  binding(expected);
  const page = record(value, "Moderation log");
  exactKeys(page, ["accountId", "localDeviceId", "localDeviceGeneration", "spaceId", "capturedAtMs", "rows",
    "partial", "nextCursor"], "Moderation log");
  if (page.accountId !== expected.accountId || page.localDeviceId !== expected.localDeviceId ||
    page.localDeviceGeneration !== expected.localDeviceGeneration || page.spaceId !== expected.spaceId) {
    throw new BridgeValidationError("Moderation log reader changed");
  }
  assertSafeCount(page.capturedAtMs, "Moderation capture time");
  assertBoolean(page.partial, "Moderation partial");
  cursor(page.nextCursor);
  const values = array(page.rows, "Moderation rows");
  if (values.length > 100) throw new BridgeValidationError("Too many moderation rows");
  const rows = values.map(row);
  if (new Set(rows.map((item) => item.operationId)).size !== rows.length) throw new BridgeValidationError("Duplicate moderation row");
  return { ...expected, capturedAtMs: page.capturedAtMs, rows, partial: page.partial, nextCursor: page.nextCursor };
}
/** ADR 0066: the Space owner voids one loss, which then takes nothing. */
export async function scopedVoidLoss(spaceId: string, lossOperationId: string): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(lossOperationId, "lossOperationId");
  await invoke<unknown>("scoped_void_loss", { spaceId, lossOperationId });
}

export async function scopedModerationLog(expected: ModerationLogBinding, after: string | null = null) {
  binding(expected); cursor(after);
  return parseModerationLogPage(await invoke("scoped_moderation_log", { spaceId: expected.spaceId, cursor: after }), expected);
}
