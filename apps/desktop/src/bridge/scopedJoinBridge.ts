// Scoped-protocol bridge: join policy, approval join links and pending join
// requests (ADR 0055 plan slice S7b2a). Mirrors the join commands registered
// from `src-tauri/src/scoped_settings_commands.rs` whose own state methods
// live in `src-tauri/src/state/scoped_space_settings.rs` (S7b1b):
// `scoped_join_policy`, `scoped_set_join_policy`, `scoped_create_join_link`,
// `scoped_join_link_text`, `scoped_join_links`, `scoped_revoke_join_link`
// (6e E1: links are governance records with their own expiry, use limit and
// approval switch), `scoped_join_guard` (6e E2 and E3: the work a link join
// pays and the surge mode that sends them to approval),
// `scoped_redeem_join_link`, `scoped_pending_join_requests`,
// `scoped_approve_join_request`, `scoped_deny_join_request`. Categories/
// search and the Space avatar from that same Rust file are their own
// sibling bridge modules
// (`scopedCategoriesBridge.ts`/`scopedAvatarBridge.ts`), matching this
// file's own narrower scope. This is the approval "share an open link"
// flow; the targeted "invite one account" flow
// (`scoped_create_invite_link`/`scoped_redeem_invite_link`) is
// `scopedInvitesBridge.ts`'s own command family, since the two produce
// different, mutually-unrecognisable link text (`yapjoin1:`/`yapinvite1:`).
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertOptionalScopedId,
  assertOptionalString,
  assertPrefixedLinkText,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
  U16_MAX,
  U32_MAX,
} from "./scopedValidation";

/** `hub_app::SCOPED_JOIN_LINK_PREFIX` (`crates/hub-app/src/scoped_join_link.rs`). */
const SCOPED_JOIN_LINK_PREFIX = "yapjoin1:";
/** `hub_app::scoped_join_link::SCOPED_JOIN_LINK_VISIBLE_CHARS`: the link carries its record id and key (6e E1), its device's addresses (ADR 0055 plan slice S17b), a signed Space name (test round 1, T8) and a bounded extension region. */
const SCOPED_JOIN_LINK_MAX_CHARS = 6_971;

/** `join_policy_wire_string`/`parse_join_policy_wire_string` in `state/scoped_space_settings.rs`: the only three values `RoomScopedJoinPolicy` can ever hold on the wire. */
export type ScopedJoinPolicy = "invite_only" | "approval" | "open";

const SCOPED_JOIN_POLICIES: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

export interface ScopedJoinPolicyResponse {
  policy: ScopedJoinPolicy;
}

export interface ScopedJoinLinkResponse {
  linkText: string;
  linkOperationId: string;
}

/** A new link's options; `null` means no expiry / no use limit. */
export interface ScopedJoinLinkOptions {
  expiresInMs: number | null;
  maxUses: number | null;
  requiresApproval: boolean;
}

/** One unrevoked link of a Space (`ScopedJoinLinkSummaryDto`). */
export interface ScopedJoinLinkSummary {
  linkOperationId: string;
  creatorAccountId: string;
  createdAtMs: number;
  expiresAtMs: number | null;
  maxUses: number | null;
  uses: number;
  requiresApproval: boolean;
  /** Whether it admits one more join now. */
  admits: boolean;
  /** Whether this device holds its key, and so can show its text. */
  own: boolean;
}

export interface ScopedJoinLinksResponse {
  links: ScopedJoinLinkSummary[];
}

/** What this device asks of joins through its links now (`ScopedJoinGuardResponse`). */
export interface ScopedJoinGuardResponse {
  /** The proof of work a link join pays, in bits. */
  workBits: number;
  /** While surge mode sends link joins to approval, when it ends. */
  surgeUntilMs: number | null;
  /** Link joins this device admitted in the last hour. */
  recentJoins: number;
}

/** Mirrors `ScopedJoinLinkRedemption`'s own three outcomes. */
export type ScopedRedeemJoinLinkResponse =
  | { outcome: "joined"; spaceId: string }
  | { outcome: "requestPending"; spaceId: string }
  /** #165: nobody answered; the join waits on this device for a member. */
  | { outcome: "queued"; spaceId: string };

export interface ScopedJoinRequestSummary {
  requesterAccountId: string;
  /** The link the request came through, if any. */
  linkOperationId: string | null;
  displayName: string | null;
  /** The requester's optional note to whoever decides. */
  note: string | null;
  requestedAtMs: number;
}

export interface ScopedPendingJoinRequestsResponse {
  requests: ScopedJoinRequestSummary[];
  /** US-08: new requests this device refused because the Space's request list was full (the requester was told to try later). */
  refusedCount: number;
  /** When this device last refused one, `null` if never. */
  lastRefusedAtMs: number | null;
}

export interface ScopedApproveJoinRequestResponse {
  inviteOperationId: string;
}

export interface ScopedDenyJoinRequestResponse {
  removed: boolean;
}

export type { ScopedOperationResponse };

function assertScopedJoinLinkText(value: unknown, field: string): asserts value is string {
  assertPrefixedLinkText(value, SCOPED_JOIN_LINK_PREFIX, SCOPED_JOIN_LINK_MAX_CHARS, field);
}

function parseScopedJoinPolicyResponse(value: unknown): ScopedJoinPolicyResponse {
  const response = record(value, "Scoped join policy response");
  exactKeys(response, ["policy"], "Scoped join policy response");
  assertClosedValue(response.policy, SCOPED_JOIN_POLICIES, "Scoped join policy response policy");
  return { policy: response.policy };
}

export function parseScopedJoinLinkResponse(value: unknown): ScopedJoinLinkResponse {
  const response = record(value, "Scoped join link response");
  exactKeys(response, ["linkText", "linkOperationId"], "Scoped join link response");
  assertScopedJoinLinkText(response.linkText, "linkText");
  assertScopedId(response.linkOperationId, "linkOperationId");
  return { linkText: response.linkText, linkOperationId: response.linkOperationId };
}

function assertOptionalCount(
  value: unknown,
  field: string,
  maxValue?: number,
): asserts value is number | null {
  if (value !== null) assertSafeCount(value, field, maxValue);
}

function parseScopedJoinLinkSummary(value: unknown): ScopedJoinLinkSummary {
  const summary = record(value, "Scoped join link summary");
  exactKeys(
    summary,
    [
      "linkOperationId",
      "creatorAccountId",
      "createdAtMs",
      "expiresAtMs",
      "maxUses",
      "uses",
      "requiresApproval",
      "admits",
      "own",
    ],
    "Scoped join link summary",
  );
  assertScopedId(summary.linkOperationId, "linkOperationId");
  assertScopedId(summary.creatorAccountId, "creatorAccountId");
  assertSafeCount(summary.createdAtMs, "Scoped join link summary createdAtMs");
  assertOptionalCount(summary.expiresAtMs, "Scoped join link summary expiresAtMs");
  assertOptionalCount(summary.maxUses, "Scoped join link summary maxUses", U16_MAX);
  assertSafeCount(summary.uses, "Scoped join link summary uses", U32_MAX);
  assertBoolean(summary.requiresApproval, "Scoped join link summary requiresApproval");
  assertBoolean(summary.admits, "Scoped join link summary admits");
  assertBoolean(summary.own, "Scoped join link summary own");
  return {
    linkOperationId: summary.linkOperationId,
    creatorAccountId: summary.creatorAccountId,
    createdAtMs: summary.createdAtMs,
    expiresAtMs: summary.expiresAtMs,
    maxUses: summary.maxUses,
    uses: summary.uses,
    requiresApproval: summary.requiresApproval,
    admits: summary.admits,
    own: summary.own,
  };
}

function parseScopedJoinGuardResponse(value: unknown): ScopedJoinGuardResponse {
  const response = record(value, "Scoped join guard response");
  exactKeys(response, ["workBits", "surgeUntilMs", "recentJoins"], "Scoped join guard response");
  assertSafeCount(response.workBits, "Scoped join guard workBits", 255);
  assertOptionalCount(response.surgeUntilMs, "Scoped join guard surgeUntilMs");
  assertSafeCount(response.recentJoins, "Scoped join guard recentJoins", U32_MAX);
  return {
    workBits: response.workBits,
    surgeUntilMs: response.surgeUntilMs,
    recentJoins: response.recentJoins,
  };
}

function parseScopedJoinLinksResponse(value: unknown): ScopedJoinLinksResponse {
  const response = record(value, "Scoped join links response");
  exactKeys(response, ["links"], "Scoped join links response");
  const links = array(response.links, "Scoped join links links").map(parseScopedJoinLinkSummary);
  return { links };
}

const SCOPED_REDEEM_JOIN_LINK_OUTCOMES = ["joined", "requestPending", "queued"] as const;

function parseScopedRedeemJoinLinkResponse(value: unknown): ScopedRedeemJoinLinkResponse {
  const response = record(value, "Scoped redeem join link response");
  exactKeys(response, ["outcome", "spaceId"], "Scoped redeem join link response");
  assertClosedValue(
    response.outcome,
    SCOPED_REDEEM_JOIN_LINK_OUTCOMES,
    "Scoped redeem join link response outcome",
  );
  assertScopedId(response.spaceId, "spaceId");
  // `response.outcome` is narrowed to the member union here, not to one
  // specific literal, so this object does not structurally line up against
  // any single arm of `ScopedRedeemJoinLinkResponse` on its own; the
  // `unknown` bridge is required for the same reason
  // `scopedMessageDto.ts`'s own identical-shape comment explains.
  return {
    outcome: response.outcome,
    spaceId: response.spaceId,
  } as unknown as ScopedRedeemJoinLinkResponse;
}

function parseScopedJoinRequestSummary(value: unknown): ScopedJoinRequestSummary {
  const summary = record(value, "Scoped join request summary");
  exactKeys(
    summary,
    ["requesterAccountId", "linkOperationId", "displayName", "note", "requestedAtMs"],
    "Scoped join request summary",
  );
  assertScopedId(summary.requesterAccountId, "requesterAccountId");
  assertOptionalScopedId(summary.linkOperationId, "linkOperationId");
  assertOptionalString(summary.displayName, "Scoped join request summary displayName");
  assertOptionalString(summary.note, "Scoped join request summary note");
  assertSafeCount(summary.requestedAtMs, "Scoped join request summary requestedAtMs");
  return {
    requesterAccountId: summary.requesterAccountId,
    linkOperationId: summary.linkOperationId,
    displayName: summary.displayName,
    note: summary.note,
    requestedAtMs: summary.requestedAtMs,
  };
}

function parseScopedPendingJoinRequestsResponse(
  value: unknown,
): ScopedPendingJoinRequestsResponse {
  const response = record(value, "Scoped pending join requests response");
  exactKeys(
    response,
    ["requests", "refusedCount", "lastRefusedAtMs"],
    "Scoped pending join requests response",
  );
  const requests = array(response.requests, "Scoped pending join requests requests").map(
    parseScopedJoinRequestSummary,
  );
  assertSafeCount(response.refusedCount, "Scoped pending join requests refusedCount");
  assertOptionalCount(response.lastRefusedAtMs, "Scoped pending join requests lastRefusedAtMs");
  return {
    requests,
    refusedCount: response.refusedCount,
    lastRefusedAtMs: response.lastRefusedAtMs,
  };
}

function parseScopedApproveJoinRequestResponse(value: unknown): ScopedApproveJoinRequestResponse {
  const response = record(value, "Scoped approve join request response");
  exactKeys(response, ["inviteOperationId"], "Scoped approve join request response");
  assertScopedId(response.inviteOperationId, "inviteOperationId");
  return { inviteOperationId: response.inviteOperationId };
}

function parseScopedDenyJoinRequestResponse(value: unknown): ScopedDenyJoinRequestResponse {
  const response = record(value, "Scoped deny join request response");
  exactKeys(response, ["removed"], "Scoped deny join request response");
  assertBoolean(response.removed, "Scoped deny join request response removed");
  return { removed: response.removed };
}

export async function scopedJoinPolicy(spaceId: string): Promise<ScopedJoinPolicyResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_join_policy", { spaceId }).then(parseScopedJoinPolicyResponse);
}

export async function scopedSetJoinPolicy(
  spaceId: string,
  policy: ScopedJoinPolicy,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_set_join_policy", { spaceId, policy }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedCreateJoinLink(
  spaceId: string,
  options: ScopedJoinLinkOptions,
): Promise<ScopedJoinLinkResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_create_join_link", {
    spaceId,
    expiresInMs: options.expiresInMs,
    maxUses: options.maxUses,
    requiresApproval: options.requiresApproval,
  }).then(parseScopedJoinLinkResponse);
}

/** The text of a link this device created and still holds the key of. */
export async function scopedJoinLinkText(
  spaceId: string,
  linkOperationId: string,
): Promise<ScopedJoinLinkResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(linkOperationId, "linkOperationId");
  return invoke<unknown>("scoped_join_link_text", { spaceId, linkOperationId }).then(
    parseScopedJoinLinkResponse,
  );
}

export async function scopedJoinLinks(spaceId: string): Promise<ScopedJoinLinksResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_join_links", { spaceId }).then(parseScopedJoinLinksResponse);
}

export async function scopedJoinGuard(spaceId: string): Promise<ScopedJoinGuardResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_join_guard", { spaceId }).then(parseScopedJoinGuardResponse);
}

export async function scopedRevokeJoinLink(
  spaceId: string,
  linkOperationId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(linkOperationId, "linkOperationId");
  return invoke<unknown>("scoped_revoke_join_link", { spaceId, linkOperationId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedRedeemJoinLink(
  linkText: string,
  displayName: string | null,
  note: string | null,
): Promise<ScopedRedeemJoinLinkResponse> {
  assertScopedJoinLinkText(linkText, "linkText");
  return invoke<unknown>("scoped_redeem_join_link", { linkText, displayName, note }).then(
    parseScopedRedeemJoinLinkResponse,
  );
}

export async function scopedPendingJoinRequests(
  spaceId: string,
): Promise<ScopedPendingJoinRequestsResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_pending_join_requests", { spaceId }).then(
    parseScopedPendingJoinRequestsResponse,
  );
}

export async function scopedApproveJoinRequest(
  spaceId: string,
  requesterAccountId: string,
): Promise<ScopedApproveJoinRequestResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(requesterAccountId, "requesterAccountId");
  return invoke<unknown>("scoped_approve_join_request", { spaceId, requesterAccountId }).then(
    parseScopedApproveJoinRequestResponse,
  );
}

export async function scopedDenyJoinRequest(
  spaceId: string,
  requesterAccountId: string,
): Promise<ScopedDenyJoinRequestResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(requesterAccountId, "requesterAccountId");
  return invoke<unknown>("scoped_deny_join_request", { spaceId, requesterAccountId }).then(
    parseScopedDenyJoinRequestResponse,
  );
}

// -- #35/#36: this device's own waiting requests, and the requests its Spaces wait on ----------

/** A join request this device sent: still `waiting`, or `declined` by the Space (shown until dismissed). */
export interface ScopedPendingJoin {
  spaceId: string;
  /** The Space's name as the link carried it; `null` when it carried none. */
  spaceName: string | null;
  requestedAtMs: number;
  status: "waiting" | "declined";
  /** #165: no member answered the link yet, so it waits for one to come online. */
  waitingForMember: boolean;
}

const SCOPED_PENDING_JOIN_STATUSES = ["waiting", "declined"] as const;

export function parseScopedPendingJoins(value: unknown): ScopedPendingJoin[] {
  const response = record(value, "Scoped pending joins");
  exactKeys(response, ["joins"], "Scoped pending joins");
  return array(response.joins, "Scoped pending joins joins").map((raw) => {
    const join = record(raw, "Scoped pending join");
    exactKeys(join, ["spaceId", "spaceName", "requestedAtMs", "status", "waitingForMember"], "Scoped pending join");
    assertScopedId(join.spaceId, "spaceId");
    assertOptionalString(join.spaceName, "Scoped pending join spaceName");
    assertSafeCount(join.requestedAtMs, "Scoped pending join requestedAtMs");
    assertClosedValue(join.status, SCOPED_PENDING_JOIN_STATUSES, "Scoped pending join status");
    assertBoolean(join.waitingForMember, "Scoped pending join waitingForMember");
    return {
      spaceId: join.spaceId,
      spaceName: join.spaceName,
      requestedAtMs: join.requestedAtMs,
      status: join.status,
      waitingForMember: join.waitingForMember,
    };
  });
}

/** The join requests this device sent and still shows (#35). */
export async function scopedPendingJoins(): Promise<ScopedPendingJoin[]> {
  return invoke<unknown>("scoped_pending_joins").then(parseScopedPendingJoins);
}

/** Stops waiting on a request, or dismisses its refusal; `true` when a row went. */
export async function scopedCancelPendingJoin(spaceId: string): Promise<boolean> {
  assertScopedId(spaceId, "spaceId");
  const removed = await invoke<unknown>("scoped_cancel_pending_join", { spaceId });
  assertBoolean(removed, "Scoped cancel pending join");
  return removed;
}

/** How many join requests wait in each Space this device can approve in (#36); Spaces with none are left out. */
export interface ScopedJoinRequestCount {
  spaceId: string;
  count: number;
}

export function parseScopedJoinRequestCounts(value: unknown): ScopedJoinRequestCount[] {
  const response = record(value, "Scoped join request counts");
  exactKeys(response, ["counts"], "Scoped join request counts");
  return array(response.counts, "Scoped join request counts counts").map((raw) => {
    const entry = record(raw, "Scoped join request count");
    exactKeys(entry, ["spaceId", "count"], "Scoped join request count");
    assertScopedId(entry.spaceId, "spaceId");
    assertSafeCount(entry.count, "Scoped join request count count", U32_MAX);
    return { spaceId: entry.spaceId, count: entry.count };
  });
}

export async function scopedJoinRequestCounts(): Promise<ScopedJoinRequestCount[]> {
  return invoke<unknown>("scoped_join_request_counts").then(parseScopedJoinRequestCounts);
}
