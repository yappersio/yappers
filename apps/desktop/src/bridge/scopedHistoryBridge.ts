// Scoped-protocol bridge: the Space's history policy for new members (ADR
// 0055 plan slice S35d, owner decision 55). Mirrors the two `scoped_*` Tauri
// commands registered from `src-tauri/src/scoped_settings_commands.rs` whose
// own state methods live in `src-tauri/src/state/scoped_space_settings.rs`:
// `scoped_history_policy`, `scoped_set_history_policy`. Its own sibling
// bridge module beside `scopedJoinBridge.ts`/`scopedCategoriesBridge.ts`/
// `scopedAvatarBridge.ts` from that same Rust file, rather than folded into
// `scopedJoinBridge.ts`: the history policy is its own Space setting, not
// part of the join policy/link/request flow that file's own doc scopes
// itself to.
//
// A channel access grant's own explicit history choice
// (`scopedChannelAccessBridge.ts`'s `scopedGrantChannelAccess`) crosses the
// same two wire values, or absent for the Space's policy, but stays that
// file's own argument rather than this module's: it travels with the grant,
// not with this Space-wide setting.
//
// `scoped_choose_join_history` (P-RANGED-HISTORY) stores the history window a
// joining device holds the Space from: a local preference, not a setting.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  assertClosedValue,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
} from "./scopedValidation";

/** `history_policy_wire_string`/`parse_history_policy_wire_string` in `state/scoped_space_settings.rs`: the only two values `RoomHistoryEntitlement` can ever hold on the wire. */
export const SCOPED_HISTORY_POLICIES = ["all_retained", "from_grant"] as const;

export type ScopedHistoryPolicy = (typeof SCOPED_HISTORY_POLICIES)[number];

export interface ScopedHistoryPolicyResponse {
  policy: ScopedHistoryPolicy;
}

export type { ScopedOperationResponse };

function parseScopedHistoryPolicyResponse(value: unknown): ScopedHistoryPolicyResponse {
  const response = record(value, "Scoped history policy response");
  exactKeys(response, ["policy"], "Scoped history policy response");
  assertClosedValue(
    response.policy,
    SCOPED_HISTORY_POLICIES,
    "Scoped history policy response policy",
  );
  return { policy: response.policy };
}

export async function scopedHistoryPolicy(spaceId: string): Promise<ScopedHistoryPolicyResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_history_policy", { spaceId }).then(
    parseScopedHistoryPolicyResponse,
  );
}

/** `scoped_choose_join_history`'s values (P-RANGED-HISTORY): how far back this device holds a Space it joins. */
export const SCOPED_JOIN_HISTORY_CHOICES = ["last_7_days", "last_30_days", "last_90_days", "all"] as const;

export type ScopedJoinHistoryChoice = (typeof SCOPED_JOIN_HISTORY_CHOICES)[number];

/** Stores the history window this device joins `spaceId` with; called right before the join. */
export async function scopedChooseJoinHistory(
  spaceId: string,
  history: ScopedJoinHistoryChoice,
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  assertClosedValue(history, SCOPED_JOIN_HISTORY_CHOICES, "Scoped join history choice");
  await invoke<unknown>("scoped_choose_join_history", { spaceId, history });
}

export async function scopedSetHistoryPolicy(
  spaceId: string,
  policy: ScopedHistoryPolicy,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_set_history_policy", { spaceId, policy }).then(
    parseScopedOperationResponse,
  );
}
