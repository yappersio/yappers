// What the window shows, told to the backend (P-PRESENCE-SCALE section 5 and D2): the Space on
// screen and its open channel keep the full session target and tell their sessions which channel
// is viewed. The Space view says what it shows (`showOnScreen`) and when it stops
// (`leaveOnScreen`); a hidden window shows nothing. Only a change is sent, once the view settled:
// a channel switch, which leaves and shows again in one commit, sends the new channel alone.

import { scopedSetOnScreen } from "../../bridge/scopedSpacesBridge";

interface OnScreen {
  spaceId: string;
  channelId: string | null;
}

let wanted: OnScreen | null = null;
let sentKey: string | null = null;
let listening = false;
let scheduled = false;

function keyOf(onScreen: OnScreen | null): string {
  return onScreen === null ? "" : `${onScreen.spaceId}/${onScreen.channelId ?? ""}`;
}

function schedule(): void {
  if (scheduled) return;
  scheduled = true;
  queueMicrotask(() => {
    scheduled = false;
    send();
  });
}

function send(): void {
  const shown = document.visibilityState === "hidden" ? null : wanted;
  const key = keyOf(shown);
  if (key === sentKey) return;
  sentKey = key;
  // Best effort: a refusal (no account yet) leaves the backend at its default, every Space full.
  void scopedSetOnScreen(shown?.spaceId ?? null, shown?.channelId ?? null).catch(() => {
    if (sentKey === key) sentKey = null;
  });
}

/** The Space view shows `spaceId` with `channelId` open (`null` for none). */
export function showOnScreen(spaceId: string, channelId: string | null): void {
  if (!listening) {
    listening = true;
    document.addEventListener("visibilitychange", send);
  }
  wanted = { spaceId, channelId };
  schedule();
}

/** The Space view of `spaceId` stopped showing; nothing is on screen until another says so. */
export function leaveOnScreen(spaceId: string): void {
  if (wanted?.spaceId !== spaceId) return;
  wanted = null;
  schedule();
}
