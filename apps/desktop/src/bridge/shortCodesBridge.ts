// Short codes (plan slice FF1): the personal friend code, Space codes for a
// join link, and the requests and joins they carry. Mirrors the Tauri
// commands in `src-tauri/src/short_code_commands.rs`, whose DTOs live in
// `state/short_codes.rs`: `friend_short_code`, `rotate_friend_short_code`,
// `create_space_short_code`, `space_short_codes`, `revoke_space_short_code`,
// `request_friend_by_code`, `request_friend_from_space` and
// `join_space_by_code`.
//
// A code travels as typed: the backend uppercases it, drops dashes and
// spaces and reads I/L as 1 and O as 0 (`features/shortCodes/shortCode.ts`
// does the same for display). Codes coming back are the displayed form,
// `XXXXX-XXXXX` for a friend code and `XXXX-XXXX` for a Space code, in
// Crockford base32. Errors are `CommandError` codes (`code_malformed`,
// `code_not_found`, `code_expired`, `code_unreachable`, `code_wrong_kind`,
// `space_codes_full`, `member_friend_code_unavailable`, `short_code_failed`),
// plus the friend request's and the scoped redemption's own.

import { invoke } from "@tauri-apps/api/core";

import type { FriendControlResponse } from "./backend";
import type { ScopedRedeemJoinLinkResponse } from "./scopedJoinBridge";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertOptionalScopedId,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
} from "./scopedValidation";

const FRIEND_CODE_PATTERN = /^[0-9A-HJKMNP-TV-Z]{5}-[0-9A-HJKMNP-TV-Z]{5}$/u;
const SPACE_CODE_PATTERN = /^[0-9A-HJKMNP-TV-Z]{4}-[0-9A-HJKMNP-TV-Z]{4}$/u;

export interface FriendShortCodeResponse {
  code: string;
}

export interface CurrentFriendShortCodeResponse {
  accountId: string;
  code: string | null;
}

/** Reads the local code without creating or publishing it; refuses an answer for another account. */
export async function currentFriendShortCode(expectedAccountId: string): Promise<CurrentFriendShortCodeResponse> {
  assertScopedId(expectedAccountId, "expectedAccountId");
  const response = record(await invoke<unknown>("current_friend_short_code"), "Current friend short code");
  exactKeys(response, ["accountId", "code"], "Current friend short code");
  assertScopedId(response.accountId, "Current friend short code accountId");
  if (response.accountId !== expectedAccountId) throw new Error("Current friend short code account is stale");
  if (response.code !== null) assertCode(response.code, FRIEND_CODE_PATTERN, "Current friend short code code");
  return { accountId: response.accountId, code: response.code };
}

/** A Space code this device shares: a join link's (`inviteOperationId` null) or an invite's. */
export interface SpaceShortCode {
  code: string;
  spaceId: string;
  inviteOperationId: string | null;
  expiresAtMs: number;
}

function assertCode(value: unknown, pattern: RegExp, field: string): asserts value is string {
  if (typeof value !== "string" || !pattern.test(value)) throw new Error(`${field} is invalid`);
}

function parseFriendShortCodeResponse(value: unknown): FriendShortCodeResponse {
  const response = record(value, "Friend short code response");
  exactKeys(response, ["code"], "Friend short code response");
  assertCode(response.code, FRIEND_CODE_PATTERN, "Friend short code response code");
  return { code: response.code };
}

function parseSpaceShortCode(value: unknown): SpaceShortCode {
  const dto = record(value, "Space short code");
  exactKeys(dto, ["code", "spaceId", "inviteOperationId", "expiresAtMs"], "Space short code");
  assertCode(dto.code, SPACE_CODE_PATTERN, "Space short code code");
  assertScopedId(dto.spaceId, "spaceId");
  assertOptionalScopedId(dto.inviteOperationId, "inviteOperationId");
  assertSafeCount(dto.expiresAtMs, "Space short code expiresAtMs");
  return {
    code: dto.code,
    spaceId: dto.spaceId,
    inviteOperationId: dto.inviteOperationId,
    expiresAtMs: dto.expiresAtMs,
  };
}

function parseSpaceShortCodes(value: unknown): SpaceShortCode[] {
  const response = record(value, "Space short codes response");
  exactKeys(response, ["codes"], "Space short codes response");
  return array(response.codes, "Space short codes response codes").map(parseSpaceShortCode);
}

function parseRevokeResponse(value: unknown): boolean {
  const response = record(value, "Revoke Space short code response");
  exactKeys(response, ["revoked"], "Revoke Space short code response");
  assertBoolean(response.revoked, "Revoke Space short code response revoked");
  return response.revoked;
}

const JOIN_OUTCOMES = ["joined", "requestPending"] as const;

function parseJoinResponse(value: unknown): ScopedRedeemJoinLinkResponse {
  const response = record(value, "Join Space by code response");
  exactKeys(response, ["outcome", "spaceId"], "Join Space by code response");
  assertClosedValue(response.outcome, JOIN_OUTCOMES, "Join Space by code response outcome");
  assertScopedId(response.spaceId, "spaceId");
  return response.outcome === "joined"
    ? { outcome: "joined", spaceId: response.spaceId }
    : { outcome: "requestPending", spaceId: response.spaceId };
}

/** The personal friend code, made on first use; each call republishes the invite behind it. */
export async function friendShortCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("friend_short_code").then(parseFriendShortCodeResponse);
}

/** A new personal friend code; the old one stops resolving within minutes. */
export async function rotateFriendShortCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("rotate_friend_short_code").then(parseFriendShortCodeResponse);
}

/**
 * A Space code for the Space's join link (it lives 7 days), or, given `targetAccountId`, for a
 * new invite of that one account (it lives as long as the invite, and its `inviteOperationId`
 * names the invite: cancelling it ends the code). The response does not say who the code is for:
 * the caller keeps that.
 */
export async function createSpaceShortCode(
  spaceId: string,
  targetAccountId: string | null = null,
): Promise<SpaceShortCode> {
  assertScopedId(spaceId, "spaceId");
  assertOptionalScopedId(targetAccountId, "targetAccountId");
  return invoke<unknown>("create_space_short_code", { spaceId, targetAccountId }).then(
    parseSpaceShortCode,
  );
}

/** The live codes this device shares for a Space (local, no network). */
export async function spaceShortCodes(spaceId: string): Promise<SpaceShortCode[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("space_short_codes", { spaceId }).then(parseSpaceShortCodes);
}

/** Stops republishing a Space code, so it dies within minutes; false when it was not shared. */
export async function revokeSpaceShortCode(code: string): Promise<boolean> {
  assertCode(code, SPACE_CODE_PATTERN, "code");
  return invoke<unknown>("revoke_space_short_code", { code }).then(parseRevokeResponse);
}

/** A friend request to whoever owns the friend code `code`, as typed. */
export function requestFriendByCode(
  code: string,
  displayName: string,
): Promise<FriendControlResponse> {
  return invoke<FriendControlResponse>("request_friend_by_code", { code, displayName });
}

/** A friend request to a Space member, through the friend code on the member's card. */
export async function requestFriendFromSpace(
  spaceId: string,
  accountId: string,
  displayName: string,
): Promise<FriendControlResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<FriendControlResponse>("request_friend_from_space", {
    spaceId,
    accountId,
    displayName,
  });
}

/** Joins the Space a code stands for, as typed; `displayName` and `note` only matter for a request. */
export async function joinSpaceByCode(
  code: string,
  displayName: string | null,
  note: string | null,
): Promise<ScopedRedeemJoinLinkResponse> {
  return invoke<unknown>("join_space_by_code", { code, displayName, note }).then(parseJoinResponse);
}
