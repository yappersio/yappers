// Fixture data for the joiner side of device pairing (pairing-backend.mjs):
// the fixed code a session shows, and the named scripts `resume_device_pairing`
// steps a session through so every `JoinerPairingSnapshot` state
// (bridge/backend.ts) can be reached for a screenshot without a real second
// device.

import { BASE_TIME_MS, hexId } from "../ids.mjs";

/** Shown in the QR code and as text; fixed, so every screenshot matches. */
export const PAIRING_CODE = "7F3K-9QRT-XM2P";

/** How long a fresh code stays valid. */
export const CODE_LIFETIME_MS = 10 * 60_000;

/**
 * Named scripts `resume_device_pairing` steps a session through, in order
 * (calling it again past the last entry repeats it). Each entry is a
 * `JoinerPairingSnapshot` step minus `session_id`; `{ state: "ready" }`
 * finishes the account instead of naming a wire state. `expired` is a
 * `"waiting"` step whose code is already past `expires_at_ms`: the real
 * wire type has no separate "expired" state, the client just computes it
 * from the code's expiry (`onboarding/PairingFlow.tsx`'s `WaitingPairing`).
 */
export const PAIRING_SCRIPTS = {
  default: [{ state: "waiting" }, { state: "catching_up" }, { state: "installing" }, { state: "ready" }],
  connecting: [{ state: "connecting" }],
  expired: [{ state: "waiting", expired: true }],
  failed: [{ state: "waiting" }, { state: "failed", reason: "timed_out" }],
  // The account already has its most devices: refused as the pairing starts.
  deviceLimit: [{ state: "failed", reason: "device_limit" }],
  recovery: [
    { state: "waiting" },
    { state: "recovery", historyUnavailable: false, reason: "interrupted" },
  ],
  discardRequired: [
    { state: "waiting" },
    { state: "discard_required", discardStarted: false, reason: "interrupted" },
  ],
  words: [
    {
      state: "comparing",
      words: ["merge", "live", "lumber", "hard"],
      approverAccountId: hexId("account:preview-approver"),
      approverDisplayName: "Alice",
      confirmed: false,
    },
  ],
  wordsTimedOut: [
    { state: "waiting" },
    { state: "comparing", words: ["merge", "live", "lumber", "hard"],
      approverAccountId: hexId("account:preview-approver"), approverDisplayName: "Alice",
      confirmed: false },
    { state: "failed", reason: "words_timed_out" },
  ],
};

export const PAIRING_SCRIPT_NAMES = Object.keys(PAIRING_SCRIPTS);

/** The account a session's `"ready"` step finishes with: paired, not this preview's own Deniz. */
export function pairedAccount() {
  const deviceId = hexId("device:preview-paired");
  return {
    state: "ready",
    accountId: hexId("account:preview-paired"),
    deviceId,
    deviceGeneration: 1,
    profile: {
      displayName: "Paired account",
      about: null,
      status: null,
      hasAvatar: false,
      photoHash: null,
      banner: null,
      revision: 1,
    },
    friendInvite: null,
    contacts: [],
    devices: {
      manifestId: hexId("manifest:preview-paired"),
      items: [
        {
          deviceId,
          deviceGeneration: 1,
          status: "active",
          isLocal: true,
          unused: false, inactive: false,
          irohEndpointId: hexId("endpoint:preview-paired"),
          name: "PREVIEW-MAC",
          platform: "macos",
          addedAtMs: BASE_TIME_MS,
          lastActiveAtMs: BASE_TIME_MS,
        },
      ],
    },
    isAdmin: false,
    backupPending: false,
    pairingApproval: null,
    pairingInvitation: null,
  };
}
