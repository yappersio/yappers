// Scoped-protocol bridge: join policy, approval join links and pending join
// requests (ADR 0055 plan slice S7b2a). Mirrors seven of the sixteen
// `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_settings_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_space_settings.rs` (S7b1b):
// `scoped_join_policy`, `scoped_set_join_policy`, `scoped_create_join_link`,
// `scoped_redeem_join_link`, `scoped_pending_join_requests`,
// `scoped_approve_join_request`, `scoped_deny_join_request`. Categories/
// search and the Space avatar from that same Rust file are their own
// sibling bridge modules
// (`scopedCategoriesBridge.ts`/`scopedAvatarBridge.ts`), matching this
// file's own narrower scope. This is the approval "share an open link"
// flow; the targeted "invite one account" flow
// (`scoped_create_invite_link`/`scoped_redeem_invite_link`) is
// `scopedInvitesBridge.ts`'s own command family, since the two produce
// different, mutually-unrecognisable link text (`hubjoin1:`/`hubinvite1:`).
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertOptionalString,
  assertPrefixedLinkText,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
} from "./scopedValidation";

/** `hub_app::SCOPED_JOIN_LINK_PREFIX` (`crates/hub-app/src/scoped_join_link.rs`). */
const SCOPED_JOIN_LINK_PREFIX = "hubjoin1:";
/** `hub_app::scoped_join_link::SCOPED_JOIN_LINK_VISIBLE_CHARS`: the link carries its device's addresses (ADR 0055 plan slice S17b) and a signed Space name (test round 1, T8). */
const SCOPED_JOIN_LINK_MAX_CHARS = 5_856;

/** `join_policy_wire_string`/`parse_join_policy_wire_string` in `state/scoped_space_settings.rs`: the only three values `RoomScopedJoinPolicy` can ever hold on the wire. */
export type ScopedJoinPolicy = "invite_only" | "approval" | "open";

const SCOPED_JOIN_POLICIES: readonly ScopedJoinPolicy[] = ["invite_only", "approval", "open"];

export interface ScopedJoinPolicyResponse {
  policy: ScopedJoinPolicy;
}

export interface ScopedJoinLinkResponse {
  linkText: string;
}

/** Mirrors `ScopedJoinLinkRedemption`'s own two outcomes. */
export type ScopedRedeemJoinLinkResponse =
  | { outcome: "joined"; spaceId: string }
  | { outcome: "requestPending"; spaceId: string };

export interface ScopedJoinRequestSummary {
  requesterAccountId: string;
  displayName: string | null;
  /** The requester's optional note to whoever decides. */
  note: string | null;
  requestedAtMs: number;
}

export interface ScopedPendingJoinRequestsResponse {
  requests: ScopedJoinRequestSummary[];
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

function parseScopedJoinLinkResponse(value: unknown): ScopedJoinLinkResponse {
  const response = record(value, "Scoped join link response");
  exactKeys(response, ["linkText"], "Scoped join link response");
  assertScopedJoinLinkText(response.linkText, "linkText");
  return { linkText: response.linkText };
}

const SCOPED_REDEEM_JOIN_LINK_OUTCOMES = ["joined", "requestPending"] as const;

function parseScopedRedeemJoinLinkResponse(value: unknown): ScopedRedeemJoinLinkResponse {
  const response = record(value, "Scoped redeem join link response");
  exactKeys(response, ["outcome", "spaceId"], "Scoped redeem join link response");
  assertClosedValue(
    response.outcome,
    SCOPED_REDEEM_JOIN_LINK_OUTCOMES,
    "Scoped redeem join link response outcome",
  );
  assertScopedId(response.spaceId, "spaceId");
  // `response.outcome` is narrowed to the two-member union here, not to one
  // specific literal, so this object does not structurally line up against
  // either single arm of `ScopedRedeemJoinLinkResponse` on its own; the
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
    ["requesterAccountId", "displayName", "note", "requestedAtMs"],
    "Scoped join request summary",
  );
  assertScopedId(summary.requesterAccountId, "requesterAccountId");
  assertOptionalString(summary.displayName, "Scoped join request summary displayName");
  assertOptionalString(summary.note, "Scoped join request summary note");
  assertSafeCount(summary.requestedAtMs, "Scoped join request summary requestedAtMs");
  return {
    requesterAccountId: summary.requesterAccountId,
    displayName: summary.displayName,
    note: summary.note,
    requestedAtMs: summary.requestedAtMs,
  };
}

function parseScopedPendingJoinRequestsResponse(
  value: unknown,
): ScopedPendingJoinRequestsResponse {
  const response = record(value, "Scoped pending join requests response");
  exactKeys(response, ["requests"], "Scoped pending join requests response");
  const requests = array(response.requests, "Scoped pending join requests requests").map(
    parseScopedJoinRequestSummary,
  );
  return { requests };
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

export async function scopedCreateJoinLink(spaceId: string): Promise<ScopedJoinLinkResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_create_join_link", { spaceId }).then(
    parseScopedJoinLinkResponse,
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
