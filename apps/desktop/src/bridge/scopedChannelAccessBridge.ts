// Scoped-protocol bridge: a channel's access list (ADR 0055 plan slice S36c,
// owner decisions 32 and 34). Mirrors the three `scoped_*` Tauri commands
// registered from `src-tauri/src/scoped_channel_access_commands.rs` whose own
// state methods live in `src-tauri/src/state/scoped_channel_access.rs`:
// `scoped_channel_access`, `scoped_grant_channel_access` and
// `scoped_revoke_channel_access`. A new channel's own access choice crosses
// with `scoped_create_channel` (`scopedSpacesBridge.ts`).
//
// A grantee crosses as `ScopedChannelGrantee` -- a member under its current
// membership incarnation, a role, or everyone -- and a mode as
// `ScopedChannelMode`, both checked before anything is invoked and read back
// strictly. A grant also takes an explicit `history`
// (`ScopedHistoryPolicy`, ADR 0055 plan slice S35d, owner decision 55) or
// `null` for the Space's own history policy (`scopedHistoryBridge.ts`'s own
// module, this file's sibling for that Space-wide setting). Every refusal is
// one of the closed `ScopedErrorCode`s:
// `scoped_rejected` for one the Space's rules decide (no `manage_channels`, a
// grantee a live grant already names, whatever its mode), `scoped_not_found`
// for a grant that is not there to revoke or a role that does not stand,
// `scoped_not_member` for a local account or member grantee that is no
// (current) member, `scoped_no_channel_access` for an account that does not
// read the channel, and `scoped_invalid_input` for input the backend's own
// parsers refuse.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import { SCOPED_HISTORY_POLICIES, type ScopedHistoryPolicy } from "./scopedHistoryBridge";
import {
  array,
  assertClosedValue,
  assertScopedId,
  exactKeys,
  parseScopedChannelGrantee,
  parseScopedOperationResponse,
  record,
  SCOPED_CHANNEL_MODES,
  scopedChannelGranteeArgument,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedOperationResponse,
} from "./scopedValidation";

export { SCOPED_HISTORY_POLICIES, type ScopedHistoryPolicy };

export {
  SCOPED_CHANNEL_MODES,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedOperationResponse,
};

export interface ScopedChannelAccessGrant {
  /** The grant's own operation id, the one a revocation names. */
  grantId: string;
  grantee: ScopedChannelGrantee;
  mode: ScopedChannelMode;
}

export interface ScopedChannelAccessResponse {
  /** Every live grant of the channel, in ascending grant id order. */
  grants: ScopedChannelAccessGrant[];
}

function parseScopedChannelAccessGrant(value: unknown): ScopedChannelAccessGrant {
  const grant = record(value, "Scoped channel access grant");
  exactKeys(grant, ["grantId", "grantee", "mode"], "Scoped channel access grant");
  assertScopedId(grant.grantId, "grantId");
  const grantee = parseScopedChannelGrantee(grant.grantee, "Scoped channel access grantee");
  assertClosedValue(grant.mode, SCOPED_CHANNEL_MODES, "Scoped channel access grant mode");
  return { grantId: grant.grantId, grantee, mode: grant.mode };
}

function parseScopedChannelAccessResponse(value: unknown): ScopedChannelAccessResponse {
  const response = record(value, "Scoped channel access response");
  exactKeys(response, ["grants"], "Scoped channel access response");
  const grants = array(response.grants, "Scoped channel access grants").map(
    parseScopedChannelAccessGrant,
  );
  return { grants };
}

/** Needs `manage_channels` and access to the channel. */
export async function scopedChannelAccess(
  spaceId: string,
  channelId: string,
): Promise<ScopedChannelAccessResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_channel_access", { spaceId, channelId }).then(
    parseScopedChannelAccessResponse,
  );
}

/**
 * Needs `manage_channels` and access to the channel; answers the grant's own
 * id. A mode or history changes by revoking a grant and granting again.
 * `history` is the grant's own explicit choice, or `null` to read the
 * Space's own history policy (ADR 0055 plan slice S35d, owner decision 55).
 */
export async function scopedGrantChannelAccess(
  spaceId: string,
  channelId: string,
  grantee: ScopedChannelGrantee,
  mode: ScopedChannelMode,
  history: ScopedHistoryPolicy | null,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  const granteeArgument = scopedChannelGranteeArgument(grantee, "grantee");
  assertClosedValue(mode, SCOPED_CHANNEL_MODES, "mode");
  if (history !== null) assertClosedValue(history, SCOPED_HISTORY_POLICIES, "history");
  return invoke<unknown>("scoped_grant_channel_access", {
    spaceId,
    channelId,
    grantee: granteeArgument,
    mode,
    history,
  }).then(parseScopedOperationResponse);
}

export async function scopedRevokeChannelAccess(
  spaceId: string,
  channelId: string,
  grantId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(grantId, "grantId");
  return invoke<unknown>("scoped_revoke_channel_access", { spaceId, channelId, grantId }).then(
    parseScopedOperationResponse,
  );
}

/** Replacement is checked under the native room-owner lock before the old rule is revoked. */
export async function scopedReplaceChannelAccess(spaceId: string, channelId: string, grantId: string,
  mode: ScopedChannelMode, history: ScopedHistoryPolicy | null): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId"); assertScopedId(channelId, "channelId"); assertScopedId(grantId, "grantId");
  assertClosedValue(mode, SCOPED_CHANNEL_MODES, "mode");
  if (history !== null) assertClosedValue(history, SCOPED_HISTORY_POLICIES, "history");
  return invoke<unknown>("scoped_replace_channel_access", { spaceId, channelId, grantId, mode, history }).then(parseScopedOperationResponse);
}
