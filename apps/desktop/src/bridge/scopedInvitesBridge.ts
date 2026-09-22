// Scoped-protocol bridge: targeted invite links (ADR 0055 plan slice
// S7b2a). Mirrors the three `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_spaces.rs` (S7b1a): `scoped_create_invite_link`,
// `scoped_cancel_invite`, `scoped_redeem_invite_link`. This is the targeted
// "invite one account" flow (S15/S17); the approval "share an open link"
// flow (`scoped_create_join_link`/`scoped_redeem_join_link`) is
// `scopedJoinBridge.ts`'s own command family, since the two produce
// different, mutually-unrecognisable link text (`hubinvite1:`/`hubjoin1:`).
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  assertPrefixedLinkText,
  assertScopedId,
  exactKeys,
  record,
} from "./scopedValidation";

/** `hub_app::SCOPED_INVITE_LINK_PREFIX` (`crates/hub-app/src/scoped_invite_link.rs`). */
const SCOPED_INVITE_LINK_PREFIX = "hubinvite1:";
/** `hub_app::scoped_invite_link::SCOPED_INVITE_LINK_VISIBLE_CHARS`. */
const SCOPED_INVITE_LINK_MAX_CHARS = 8_192;

export interface ScopedInviteLinkResponse {
  linkText: string;
  inviteOperationId: string;
}

export interface ScopedCancelInviteResponse {
  cancellationOperationId: string;
}

export interface ScopedRedeemInviteLinkResponse {
  spaceId: string;
}

function assertScopedInviteLinkText(value: unknown, field: string): asserts value is string {
  assertPrefixedLinkText(value, SCOPED_INVITE_LINK_PREFIX, SCOPED_INVITE_LINK_MAX_CHARS, field);
}

function parseScopedInviteLinkResponse(value: unknown): ScopedInviteLinkResponse {
  const response = record(value, "Scoped invite link response");
  exactKeys(response, ["linkText", "inviteOperationId"], "Scoped invite link response");
  assertScopedInviteLinkText(response.linkText, "linkText");
  assertScopedId(response.inviteOperationId, "inviteOperationId");
  return { linkText: response.linkText, inviteOperationId: response.inviteOperationId };
}

function parseScopedCancelInviteResponse(value: unknown): ScopedCancelInviteResponse {
  const response = record(value, "Scoped cancel invite response");
  exactKeys(response, ["cancellationOperationId"], "Scoped cancel invite response");
  assertScopedId(response.cancellationOperationId, "cancellationOperationId");
  return { cancellationOperationId: response.cancellationOperationId };
}

function parseScopedRedeemInviteLinkResponse(value: unknown): ScopedRedeemInviteLinkResponse {
  const response = record(value, "Scoped redeem invite link response");
  exactKeys(response, ["spaceId"], "Scoped redeem invite link response");
  assertScopedId(response.spaceId, "spaceId");
  return { spaceId: response.spaceId };
}

export async function scopedCreateInviteLink(
  spaceId: string,
  targetAccountId: string,
): Promise<ScopedInviteLinkResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(targetAccountId, "targetAccountId");
  return invoke<unknown>("scoped_create_invite_link", { spaceId, targetAccountId }).then(
    parseScopedInviteLinkResponse,
  );
}

export async function scopedCancelInvite(
  spaceId: string,
  inviteOperationId: string,
): Promise<ScopedCancelInviteResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(inviteOperationId, "inviteOperationId");
  return invoke<unknown>("scoped_cancel_invite", { spaceId, inviteOperationId }).then(
    parseScopedCancelInviteResponse,
  );
}

export async function scopedRedeemInviteLink(linkText: string): Promise<ScopedRedeemInviteLinkResponse> {
  assertScopedInviteLinkText(linkText, "linkText");
  return invoke<unknown>("scoped_redeem_invite_link", { linkText }).then(
    parseScopedRedeemInviteLinkResponse,
  );
}
