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

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
} from "./scopedValidation";

export interface ScopedSpaceBan {
  accountId: string;
  /** Every effective ban of `accountId`, ascending: never empty. */
  banOperationIds: string[];
}

/** What the local account may do about one Space's membership: `canKick`, `canBan` and `canUnban` are its own permission bits (the owner holds every one), and every member but the owner may leave. `bans` is empty unless `canUnban`. */
export interface ScopedSpaceModeration {
  canKick: boolean;
  canBan: boolean;
  canUnban: boolean;
  canLeave: boolean;
  bans: ScopedSpaceBan[];
}

export type { ScopedOperationResponse };

function parseScopedSpaceBan(value: unknown): ScopedSpaceBan {
  const ban = record(value, "Scoped space ban");
  exactKeys(ban, ["accountId", "banOperationIds"], "Scoped space ban");
  assertScopedId(ban.accountId, "accountId");
  const banOperationIds = array(ban.banOperationIds, "Scoped space ban banOperationIds").map(
    (operationId) => {
      assertScopedId(operationId, "banOperationId");
      return operationId;
    },
  );
  if (banOperationIds.length === 0) {
    throw new Error("Scoped space ban banOperationIds is invalid");
  }
  return { accountId: ban.accountId, banOperationIds };
}

function parseScopedSpaceModeration(value: unknown): ScopedSpaceModeration {
  const response = record(value, "Scoped space moderation response");
  exactKeys(
    response,
    ["canKick", "canBan", "canUnban", "canLeave", "bans"],
    "Scoped space moderation response",
  );
  assertBoolean(response.canKick, "Scoped space moderation canKick");
  assertBoolean(response.canBan, "Scoped space moderation canBan");
  assertBoolean(response.canUnban, "Scoped space moderation canUnban");
  assertBoolean(response.canLeave, "Scoped space moderation canLeave");
  const bans = array(response.bans, "Scoped space moderation bans").map(parseScopedSpaceBan);
  return {
    canKick: response.canKick,
    canBan: response.canBan,
    canUnban: response.canUnban,
    canLeave: response.canLeave,
    bans,
  };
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

export async function scopedBanMember(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_ban_member", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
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
  return invoke<unknown>("scoped_leave_space", { spaceId }).then(parseScopedOperationResponse);
}

export async function scopedSpaceModeration(spaceId: string): Promise<ScopedSpaceModeration> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_moderation", { spaceId }).then(
    parseScopedSpaceModeration,
  );
}
