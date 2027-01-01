// The notification gate's decisions in the desktop log (test 0.0.1 #57): each piece of news that
// is shown or suppressed is reported with its kind and the reason, never its content or ids, so
// an exported log tells why a notification did or did not come. The desktop logs only the words
// it knows. Best effort: the preview and the tests have no native side.

import { invoke, isTauri } from "@tauri-apps/api/core";

export type GateReason =
  | "none"
  | "do_not_disturb"
  | "notifications_off"
  | "no_toast"
  | "viewing"
  | "rate_limited"
  | "space_muted"
  | "channel_muted"
  | "chat_muted"
  | "kind_disabled"
  | "quiet"
  | "duplicate"
  | "level_mentions"
  | "level_nothing"
  | "late_history"
  | "permission_denied"
  | "not_current"
  | "decision_null"
  | "group_silent"
  | "chat_locked"
  | "already_read"
  | "sound_stuck";

const KNOWN_KINDS = new Set([
  "directMessage",
  "channelMessage",
  "mention",
  "roleMention",
  "reply",
  "friendRequest",
  "friendAccepted",
  "spaceInvite",
  "call",
]);

function send(kind: string, outcome: "shown" | "suppressed", reason: GateReason): void {
  try {
    if (!isTauri()) return;
    void invoke("log_notification_gate", {
      kind: KNOWN_KINDS.has(kind) ? kind : "other",
      outcome,
      reason,
    }).catch(() => undefined);
  } catch {
    // No native side: nothing to log to.
  }
}

/** Logs that news of `kind` was not shown, and why. */
export function logSuppressed(kind: string, reason: GateReason): void {
  send(kind, "suppressed", reason);
}

/** Logs that news of `kind` raised a system notification. */
export function logShown(kind: string): void {
  send(kind, "shown", "none");
}
