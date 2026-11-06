import { suppressInboxChange } from "../state/inboxLocalChanges";
import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: kick, ban, unban and leave, and the local
// account's standing to use them (ADR 0055 plan slice S36a). Mirrors the five
// `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_moderation_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_moderation.rs`: `scoped_kick_member`,
// `scoped_ban_member`, `scoped_unban_member`, `scoped_leave_space` and
// `scoped_space_moderation`. Every write answers the shared
// `ScopedOperationResponse`, and every refusal is one of the closed
// `ScopedErrorCode`s: `scoped_rejected` for one the Space's rules decide (no
// kick, ban or unban permission, the owner as subject, a second ban),
// `scoped_not_found` for an unban with no ban to lift, and
// `scoped_not_member` for a subject or local account that is no member.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.
//
// P-MODERATION-SCALE adds a member's purge (alone, or riding a ban), a prune
// of old content, a channel's slow mode, the Space's new-member wait, the dry
// runs that count what a purge or prune deletes on this device, and a
// composer's pacing: `scoped_purge_member`, `scoped_purge_preview`,
// `scoped_prune_content`, `scoped_prune_preview`, `scoped_set_slow_mode`,
// `scoped_set_new_member_wait` and `scoped_send_pacing`.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedOperationsResponse,
  record,
  U16_MAX,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
} from "./scopedValidation";

export interface ScopedSpaceBan {
  accountId: string;
  /** Every effective ban of `accountId`, ascending: never empty. */
  banOperationIds: string[];
  /** When the ban was made; `null` while this device does not know. */
  bannedAtMs: number | null;
  /** Who banned `accountId`; `null` while this device does not know. */
  bannedByAccountId: string | null;
}

/** What the local account may do about one Space's membership: `canKick`, `canBan` and `canUnban` are its own permission bits (the owner holds every one), and every member but the owner may leave. `canPurge` is its `delete_others_messages` bit, `canPrune` that and `manage_channels`, `canSetNewMemberWait` its `manage_space` bit; `newMemberWaitMinutes` is the Space's new-member wait, 0 for off. */
export interface ScopedSpaceModeration {
  canKick: boolean;
  canBan: boolean;
  canUnban: boolean;
  canLeave: boolean;
  canPurge: boolean;
  canPrune: boolean;
  canSetNewMemberWait: boolean;
  newMemberWaitMinutes: number;
}

/** How far back a purge reaches: the last hour, day or week, or every message. */
export const SCOPED_PURGE_WINDOWS = ["hour", "day", "week", "all"] as const;
export type ScopedPurgeWindow = (typeof SCOPED_PURGE_WINDOWS)[number];

/** What a purge would delete on this device: at least `messages`; `capped` when a channel held more than the count reads. */
export interface ScopedPurgePreview {
  messages: number;
  capped: boolean;
}

/** What a prune would delete on this device: at least `messages` and `attachments`, the oldest signed at `oldestAtMs`. */
export interface ScopedPrunePreview {
  messages: number;
  attachments: number;
  oldestAtMs: number | null;
  capped: boolean;
}

export const SCOPED_SEND_PACES = ["tooFast", "slowMode", "newMemberWait"] as const;
export type ScopedSendPace = (typeof SCOPED_SEND_PACES)[number];

/** A composer's pacing in one channel: its slow mode in seconds, the Space's new-member wait in minutes, whether the reader is exempt, how long its next message waits, and when the reader's newcomer limits end while it is on them. */
export interface ScopedSendPacing {
  slowModeSeconds: number;
  newMemberWaitMinutes: number;
  exempt: boolean;
  wait: { pace: ScopedSendPace; untilMs: number } | null;
  newcomerUntilMs: number | null;
}

export type { ScopedOperationResponse, ScopedOperationsResponse };

function parseScopedSpaceBan(value: unknown): ScopedSpaceBan {
  const ban = record(value, "Scoped space ban");
  exactKeys(ban, ["accountId", "banOperationIds", "bannedAtMs", "bannedByAccountId"], "Scoped space ban");
  assertScopedId(ban.accountId, "accountId");
  if (ban.bannedAtMs !== null) assertSafeCount(ban.bannedAtMs, "Scoped space ban bannedAtMs");
  if (ban.bannedByAccountId !== null) assertScopedId(ban.bannedByAccountId, "bannedByAccountId");
  const banOperationIds = array(ban.banOperationIds, "Scoped space ban banOperationIds").map(
    (operationId) => {
      assertScopedId(operationId, "banOperationId");
      return operationId;
    },
  );
  if (banOperationIds.length === 0) {
    throw new BridgeValidationError("Scoped space ban banOperationIds is invalid");
  }
  return {
    accountId: ban.accountId,
    banOperationIds,
    bannedAtMs: ban.bannedAtMs,
    bannedByAccountId: ban.bannedByAccountId,
  };
}

function parseScopedSpaceModeration(value: unknown): ScopedSpaceModeration {
  const response = record(value, "Scoped space moderation response");
  exactKeys(
    response,
    [
      "canKick",
      "canBan",
      "canUnban",
      "canLeave",
      "canPurge",
      "canPrune",
      "canSetNewMemberWait",
      "newMemberWaitMinutes",
    ],
    "Scoped space moderation response",
  );
  assertBoolean(response.canKick, "Scoped space moderation canKick");
  assertBoolean(response.canBan, "Scoped space moderation canBan");
  assertBoolean(response.canUnban, "Scoped space moderation canUnban");
  assertBoolean(response.canLeave, "Scoped space moderation canLeave");
  assertBoolean(response.canPurge, "Scoped space moderation canPurge");
  assertBoolean(response.canPrune, "Scoped space moderation canPrune");
  assertBoolean(response.canSetNewMemberWait, "Scoped space moderation canSetNewMemberWait");
  assertSafeCount(
    response.newMemberWaitMinutes,
    "Scoped space moderation newMemberWaitMinutes",
    U16_MAX,
  );
  return {
    canKick: response.canKick,
    canBan: response.canBan,
    canUnban: response.canUnban,
    canLeave: response.canLeave,
    canPurge: response.canPurge,
    canPrune: response.canPrune,
    canSetNewMemberWait: response.canSetNewMemberWait,
    newMemberWaitMinutes: response.newMemberWaitMinutes,
  };
}

function parseScopedPurgePreview(value: unknown): ScopedPurgePreview {
  const response = record(value, "Scoped purge preview");
  exactKeys(response, ["messages", "capped"], "Scoped purge preview");
  assertSafeCount(response.messages, "Scoped purge preview messages");
  assertBoolean(response.capped, "Scoped purge preview capped");
  return { messages: response.messages, capped: response.capped };
}

function parseScopedPrunePreview(value: unknown): ScopedPrunePreview {
  const response = record(value, "Scoped prune preview");
  exactKeys(response, ["messages", "attachments", "oldestAtMs", "capped"], "Scoped prune preview");
  assertSafeCount(response.messages, "Scoped prune preview messages");
  assertSafeCount(response.attachments, "Scoped prune preview attachments");
  if (response.oldestAtMs !== null)
    assertSafeCount(response.oldestAtMs, "Scoped prune preview oldestAtMs");
  assertBoolean(response.capped, "Scoped prune preview capped");
  return {
    messages: response.messages,
    attachments: response.attachments,
    oldestAtMs: response.oldestAtMs,
    capped: response.capped,
  };
}

export function parseScopedSendPacing(value: unknown): ScopedSendPacing {
  const response = record(value, "Scoped send pacing");
  exactKeys(
    response,
    ["slowModeSeconds", "newMemberWaitMinutes", "exempt", "wait", "newcomerUntilMs"],
    "Scoped send pacing",
  );
  assertSafeCount(response.slowModeSeconds, "Scoped send pacing slowModeSeconds", U16_MAX);
  assertSafeCount(
    response.newMemberWaitMinutes,
    "Scoped send pacing newMemberWaitMinutes",
    U16_MAX,
  );
  assertBoolean(response.exempt, "Scoped send pacing exempt");
  let wait: ScopedSendPacing["wait"] = null;
  if (response.wait !== null) {
    const raw = record(response.wait, "Scoped send pacing wait");
    exactKeys(raw, ["pace", "untilMs"], "Scoped send pacing wait");
    assertClosedValue(raw.pace, SCOPED_SEND_PACES, "Scoped send pacing pace");
    assertSafeCount(raw.untilMs, "Scoped send pacing untilMs");
    wait = { pace: raw.pace, untilMs: raw.untilMs };
  }
  let newcomerUntilMs: number | null = null;
  if (response.newcomerUntilMs !== null) {
    assertSafeCount(response.newcomerUntilMs, "Scoped send pacing newcomerUntilMs");
    newcomerUntilMs = response.newcomerUntilMs;
  }
  return {
    slowModeSeconds: response.slowModeSeconds,
    newMemberWaitMinutes: response.newMemberWaitMinutes,
    exempt: response.exempt,
    wait,
    newcomerUntilMs,
  };
}

function assertPurgeWindow(value: unknown): asserts value is ScopedPurgeWindow {
  assertClosedValue(value, SCOPED_PURGE_WINDOWS, "window");
}

function assertChannelIds(channelIds: readonly string[] | null): void {
  for (const channelId of channelIds ?? []) assertScopedId(channelId, "channelId");
}

export async function scopedKickMember(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_kick_member", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
}

/** Bans the account; with `purge`, the same batch deletes its messages within that window. */
export async function scopedBanMember(
  spaceId: string,
  accountId: string,
  purge: ScopedPurgeWindow | null,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  if (purge !== null) assertPurgeWindow(purge);
  return invoke<unknown>("scoped_ban_member", { spaceId, accountId, purge }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedPurgeMember(
  spaceId: string,
  accountId: string,
  window: ScopedPurgeWindow,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  assertPurgeWindow(window);
  return invoke<unknown>("scoped_purge_member", { spaceId, accountId, window }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedPurgePreview(
  spaceId: string,
  accountId: string,
  window: ScopedPurgeWindow,
): Promise<ScopedPurgePreview> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  assertPurgeWindow(window);
  return invoke<unknown>("scoped_purge_preview", { spaceId, accountId, window }).then(
    parseScopedPurgePreview,
  );
}

/** Prunes the content signed before `beforeMs` of `channelIds`, or of every text channel for `null`. */
export async function scopedPruneContent(
  spaceId: string,
  channelIds: readonly string[] | null,
  beforeMs: number,
  keepPinned: boolean,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertChannelIds(channelIds);
  assertSafeCount(beforeMs, "beforeMs");
  return invoke<unknown>("scoped_prune_content", {
    spaceId,
    channelIds,
    beforeMs,
    keepPinned,
  }).then(parseScopedOperationsResponse);
}

export async function scopedPrunePreview(
  spaceId: string,
  channelIds: readonly string[] | null,
  beforeMs: number,
  keepPinned: boolean,
): Promise<ScopedPrunePreview> {
  assertScopedId(spaceId, "spaceId");
  assertChannelIds(channelIds);
  assertSafeCount(beforeMs, "beforeMs");
  return invoke<unknown>("scoped_prune_preview", {
    spaceId,
    channelIds,
    beforeMs,
    keepPinned,
  }).then(parseScopedPrunePreview);
}

export async function scopedSetSlowMode(
  spaceId: string,
  channelId: string,
  seconds: number,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertSafeCount(seconds, "seconds", U16_MAX);
  return invoke<unknown>("scoped_set_slow_mode", { spaceId, channelId, seconds }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedSetNewMemberWait(
  spaceId: string,
  minutes: number,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertSafeCount(minutes, "minutes", U16_MAX);
  return invoke<unknown>("scoped_set_new_member_wait", { spaceId, minutes }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedSendPacing(
  spaceId: string,
  channelId: string,
): Promise<ScopedSendPacing> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_send_pacing", { spaceId, channelId }).then(parseScopedSendPacing);
}

export async function scopedUnbanMember(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_unban_member", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedLeaveSpace(spaceId: string): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  suppressInboxChange(`spaceRemoved:${spaceId}`);
  return invoke<unknown>("scoped_leave_space", { spaceId }).then(parseScopedOperationResponse);
}

export async function scopedSpaceModeration(spaceId: string): Promise<ScopedSpaceModeration> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_moderation", { spaceId }).then(parseScopedSpaceModeration);
}

/** The Space's banned accounts, ascending by account id. Needs the ban or unban permission. */
export async function scopedSpaceBans(spaceId: string): Promise<ScopedSpaceBan[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_bans", { spaceId }).then((value) => {
    const response = record(value, "Scoped space bans response");
    exactKeys(response, ["bans"], "Scoped space bans response");
    return array(response.bans, "Scoped space bans").map(parseScopedSpaceBan);
  });
}
