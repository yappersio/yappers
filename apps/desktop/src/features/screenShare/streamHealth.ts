// How a stream is doing, as the LIVE badge's dot says it (owner decision, 2026-11-05): no toast
// repeats "weak connection" while a stream runs; the dot inside the badge is good, weak or bad,
// and hovering it says what is wrong. Pure.
//
//   - The sharer's side: the share lowered its quality (a slow upload, the relay limit). The
//     backend says it with each step down and never says it recovered, so the dot is weak for
//     `SHARER_WEAK_MS` after the last one.
//   - The viewer's side: the picture is catching up (weak) or the link is being made again (bad)
//     for as long as the watch controller holds that notice.

import type { ShareNotice, ViewerNotice } from "../../bridge/screenShareBridge";

export type StreamHealth = "good" | "weak" | "bad";

/** What is wrong with a stream; `null` is nothing. */
export type StreamHealthCause = ShareNotice | ViewerNotice;

/** How long a lowered quality keeps the sharer's dot weak. */
export const SHARER_WEAK_MS = 30_000;

export function streamHealth(cause: StreamHealthCause | null): StreamHealth {
  if (cause === null) return "good";
  return cause === "reconnecting" ? "bad" : "weak";
}

/** The viewer's cause from the watch's two notices: the link outranks the picture. */
export function viewerCause(notice: ViewerNotice | null, catchingUp: boolean): StreamHealthCause | null {
  if (notice === "reconnecting") return "reconnecting";
  return catchingUp ? "catching_up" : null;
}
