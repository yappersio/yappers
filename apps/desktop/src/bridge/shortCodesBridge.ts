import { BridgeValidationError } from "./commandErrors";
// Short codes (plan slice FF1, R-FRIEND-1): the short and permanent friend
// codes, Space codes for a join link, what a code stands for, and the
// requests and joins they carry. Mirrors the Tauri commands in
// `src-tauri/src/short_code_commands.rs`, whose DTOs live in
// `state/short_codes.rs`: `friend_short_code`, `rotate_friend_short_code`,
// `permanent_friend_code`, `rotate_permanent_friend_code`,
// `create_space_short_code`, `space_join_link_code`, `space_short_codes`, `revoke_space_short_code`,
// `resolve_short_code`, `request_friend_by_code`, `request_friend_from_space`
// and `join_space_by_code`.
//
// A code travels as typed: the backend uppercases it, drops dashes and
// spaces and reads I/L as 1 and O as 0 (`features/shortCodes/shortCode.ts`
// does the same for display). A daily friend code comes back as
// `XXXXX-XXXXX`, in Crockford base32; a permanent friend code and a Space
// code are lookup codes, `YAPPERS:` and 26 uppercase base32 characters (a
// 128-bit fingerprint, `hub_core::friend_code`). A request or join by code names
// the account or Space its preview showed; a code that by then stands for
// another is refused `code_target_changed`. Errors are `CommandError` codes
// (`code_malformed`, `code_not_found`, `code_expired`, `code_unreachable`,
// `code_wrong_kind`, `code_target_changed`, `space_codes_full`,
// `member_friend_code_unavailable`, `short_code_failed`), plus the friend
// request's and the scoped redemption's own.

import { invoke } from "@tauri-apps/api/core";

import type { FriendControlResponse } from "./backend";
import { parseFriendControlResponse } from "./contactsBridge";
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

const SHORT_CODE_PATTERN = /^[0-9A-HJKMNP-TV-Z]{5}-[0-9A-HJKMNP-TV-Z]{5}$/u;
const LOOKUP_CODE_PATTERN = /^YAPPERS:[A-Z2-7]{25}[AEIMQUY4]$/u;

export interface FriendShortCodeResponse {
  code: string;
}

/** What a code stands for: the preview shown before a request or a join goes out. */
export type ResolvedShortCode =
  | { kind: "friend"; accountId: string; displayName: string | null; requestNeedsWork: boolean }
  | { kind: "space_invite"; spaceId: string }
  | { kind: "space_join"; spaceId: string };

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
  if (response.accountId !== expectedAccountId) throw new BridgeValidationError("Current friend short code account is stale");
  if (response.code !== null) assertCode(response.code, SHORT_CODE_PATTERN, "Current friend short code code");
  return { accountId: response.accountId, code: response.code };
}

/** How long a Space's 10-character short code works, picked when it is made. */
export type SpaceCodeLifetime = "day" | "week" | "month" | "never";

export const SPACE_CODE_LIFETIMES: readonly SpaceCodeLifetime[] = ["day", "week", "month", "never"];

/**
 * A Space code this device shares, a lookup code: a join link's (`inviteOperationId` null) or an
 * invite's. `expiresAtMs` null: it lives until the link or the code is revoked. Its short code
 * (`XXXXX-XXXXX`) stands for the same link while it lives (`shortCode` null once it ended);
 * `shortCodeLifetime` is the lifetime it was made with (null before one was made), and
 * `shortCodeExpiresAtMs` when it stops (null: until rotated or revoked, or none lives).
 */
export interface SpaceShortCode {
  code: string;
  spaceId: string;
  inviteOperationId: string | null;
  expiresAtMs: number | null;
  shortCode: string | null;
  shortCodeLifetime: SpaceCodeLifetime | null;
  shortCodeExpiresAtMs: number | null;
}

function assertCode(value: unknown, pattern: RegExp, field: string): asserts value is string {
  if (typeof value !== "string" || !pattern.test(value)) throw new BridgeValidationError(`${field} is invalid`);
}

function parseFriendShortCodeResponse(value: unknown): FriendShortCodeResponse {
  const response = record(value, "Friend short code response");
  exactKeys(response, ["code"], "Friend short code response");
  assertCode(response.code, SHORT_CODE_PATTERN, "Friend short code response code");
  return { code: response.code };
}

function parsePermanentFriendCodeResponse(value: unknown): FriendShortCodeResponse {
  const response = record(value, "Permanent friend code response");
  exactKeys(response, ["code"], "Permanent friend code response");
  assertCode(response.code, LOOKUP_CODE_PATTERN, "Permanent friend code response code");
  return { code: response.code };
}

/** `hub_core::limits::DISPLAY_NAME_BYTES`; a name in UTF-16 is never longer than in UTF-8. */
const DISPLAY_NAME_MAX_LENGTH = 128;

function parseResolvedShortCode(value: unknown): ResolvedShortCode {
  const response = record(value, "Resolved short code");
  if (response.kind === "friend") {
    exactKeys(response, ["kind", "accountId", "displayName", "requestNeedsWork"], "Resolved short code");
    if (typeof response.requestNeedsWork !== "boolean") {
      throw new BridgeValidationError("Resolved short code requestNeedsWork is invalid");
    }
    assertScopedId(response.accountId, "Resolved short code accountId");
    const name = response.displayName;
    if (
      name !== null &&
      (typeof name !== "string" || name.length === 0 || name.length > DISPLAY_NAME_MAX_LENGTH)
    ) {
      throw new BridgeValidationError("Resolved short code displayName is invalid");
    }
    return {
      kind: "friend",
      accountId: response.accountId,
      displayName: name,
      requestNeedsWork: response.requestNeedsWork,
    };
  }
  exactKeys(response, ["kind", "spaceId"], "Resolved short code");
  assertClosedValue(response.kind, SPACE_CODE_KINDS, "Resolved short code kind");
  assertScopedId(response.spaceId, "Resolved short code spaceId");
  return { kind: response.kind, spaceId: response.spaceId };
}

const SPACE_CODE_KINDS = ["space_invite", "space_join"] as const;

function parseSpaceShortCode(value: unknown): SpaceShortCode {
  const dto = record(value, "Space short code");
  exactKeys(
    dto,
    [
      "code",
      "spaceId",
      "inviteOperationId",
      "expiresAtMs",
      "shortCode",
      "shortCodeLifetime",
      "shortCodeExpiresAtMs",
    ],
    "Space short code",
  );
  assertCode(dto.code, LOOKUP_CODE_PATTERN, "Space short code code");
  assertScopedId(dto.spaceId, "spaceId");
  assertOptionalScopedId(dto.inviteOperationId, "inviteOperationId");
  if (dto.expiresAtMs !== null) assertSafeCount(dto.expiresAtMs, "Space short code expiresAtMs");
  if (dto.shortCode !== null) assertCode(dto.shortCode, SHORT_CODE_PATTERN, "Space short code shortCode");
  if (dto.shortCodeLifetime !== null) {
    assertClosedValue(dto.shortCodeLifetime, SPACE_CODE_LIFETIMES, "Space short code shortCodeLifetime");
  }
  if (dto.shortCodeExpiresAtMs !== null) {
    assertSafeCount(dto.shortCodeExpiresAtMs, "Space short code shortCodeExpiresAtMs");
  }
  return {
    code: dto.code,
    spaceId: dto.spaceId,
    inviteOperationId: dto.inviteOperationId,
    expiresAtMs: dto.expiresAtMs,
    shortCode: dto.shortCode,
    shortCodeLifetime: dto.shortCodeLifetime,
    shortCodeExpiresAtMs: dto.shortCodeExpiresAtMs,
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

/** The day's friend code, made anew once its day ends; each call republishes the invite behind it. */
export async function friendShortCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("friend_short_code").then(parseFriendShortCodeResponse);
}

/** A new short friend code; the old one stops resolving within minutes. */
export async function rotateFriendShortCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("rotate_friend_short_code").then(parseFriendShortCodeResponse);
}

/** The permanent friend code (`YAPPERS:`), made on first use, for QR, link or copy. */
export async function permanentFriendCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("permanent_friend_code").then(parsePermanentFriendCodeResponse);
}

/** A new permanent friend code; the old one stops resolving within minutes. */
export async function rotatePermanentFriendCode(): Promise<FriendShortCodeResponse> {
  return invoke<unknown>("rotate_permanent_friend_code").then(parsePermanentFriendCodeResponse);
}

/** What a short or permanent code stands for, as typed, without acting on it. */
export async function resolveShortCode(code: string): Promise<ResolvedShortCode> {
  return invoke<unknown>("resolve_short_code", { code }).then(parseResolvedShortCode);
}

function assertOptionalLifetime(value: SpaceCodeLifetime | null): void {
  if (value !== null) assertClosedValue(value, SPACE_CODE_LIFETIMES, "shortLifetime");
}

/**
 * A Space code for the Space's join link (it lives 7 days), or, given `targetAccountId`, for a
 * new invite of that one account (it lives as long as the invite, and its `inviteOperationId`
 * names the invite: cancelling it ends the code). Its short code, when one is made, lives
 * `shortLifetime` (null: a week). The response does not say who the code is for: the caller keeps
 * that.
 */
export async function createSpaceShortCode(
  spaceId: string,
  targetAccountId: string | null = null,
  shortLifetime: SpaceCodeLifetime | null = null,
): Promise<SpaceShortCode> {
  assertScopedId(spaceId, "spaceId");
  assertOptionalScopedId(targetAccountId, "targetAccountId");
  assertOptionalLifetime(shortLifetime);
  return invoke<unknown>("create_space_short_code", { spaceId, targetAccountId, shortLifetime }).then(
    parseSpaceShortCode,
  );
}

/**
 * The code of the Space's join link `linkOperationId` (one this device made, still admitting):
 * the kept one, else a new one; it lives as long as the link. A new short code lives
 * `shortLifetime` (null: as the ended one did, else a week).
 */
export async function spaceJoinLinkCode(
  spaceId: string,
  linkOperationId: string,
  shortLifetime: SpaceCodeLifetime | null = null,
): Promise<SpaceShortCode> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(linkOperationId, "linkOperationId");
  assertOptionalLifetime(shortLifetime);
  return invoke<unknown>("space_join_link_code", { spaceId, linkOperationId, shortLifetime }).then(
    parseSpaceShortCode,
  );
}

/**
 * A new short code for the Space code `code`, living `shortLifetime` (null: as the old one did):
 * the old short code stops working at once. The `YAPPERS:` code and the full link stay.
 */
export async function rotateSpaceShortCode(
  code: string,
  shortLifetime: SpaceCodeLifetime | null = null,
): Promise<SpaceShortCode> {
  assertCode(code, LOOKUP_CODE_PATTERN, "code");
  assertOptionalLifetime(shortLifetime);
  return invoke<unknown>("rotate_space_short_code", { code, shortLifetime }).then(parseSpaceShortCode);
}

/** The live codes this device shares for a Space (local, no network). */
export async function spaceShortCodes(spaceId: string): Promise<SpaceShortCode[]> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("space_short_codes", { spaceId }).then(parseSpaceShortCodes);
}

/** Stops sharing a Space code and retires it: it reads as not found once the retirement is written (at once while the network runs). False when it was not shared. */
export async function revokeSpaceShortCode(code: string): Promise<boolean> {
  assertCode(code, LOOKUP_CODE_PATTERN, "code");
  return invoke<unknown>("revoke_space_short_code", { code }).then(parseRevokeResponse);
}

/**
 * A friend request to whoever owns the friend code `code`, as typed, once it still stands for
 * `expectedAccountId`, the account its preview showed.
 */
export async function requestFriendByCode(
  code: string,
  displayName: string,
  expectedAccountId: string,
): Promise<FriendControlResponse> {
  assertScopedId(expectedAccountId, "expectedAccountId");
  return invoke<unknown>("request_friend_by_code", { code, displayName, expectedAccountId })
    .then(parseFriendControlResponse);
}

/** A friend request to a Space member, through the friend code on the member's card. */
export async function requestFriendFromSpace(
  spaceId: string,
  accountId: string,
  displayName: string,
): Promise<FriendControlResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("request_friend_from_space", { spaceId, accountId, displayName })
    .then(parseFriendControlResponse);
}

/**
 * Joins the Space a code stands for, as typed, once it still names `expectedSpaceId`, the Space
 * its preview showed; `displayName` and `note` only matter for a request.
 */
export async function joinSpaceByCode(
  code: string,
  displayName: string | null,
  note: string | null,
  expectedSpaceId: string,
): Promise<ScopedRedeemJoinLinkResponse> {
  assertScopedId(expectedSpaceId, "expectedSpaceId");
  return invoke<unknown>("join_space_by_code", { code, displayName, note, expectedSpaceId }).then(
    parseJoinResponse,
  );
}
