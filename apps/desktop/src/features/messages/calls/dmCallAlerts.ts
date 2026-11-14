// How a DM call gets the person's attention (test round 1, wave 3): the ring that plays while a
// call comes in and the ringback while one goes out, in the look's sound palette
// (`app/notifications/soundPalettes.ts`), the system notification of a ring, and the words of the
// quiet notices a finished call earns. The rules follow the notifications' (plan slice T5): Do Not
// Disturb silences the sounds and the notification, the sounds also stop at volume zero or when
// they are off, and a notification is only for a window the reader cannot see -- the card shows
// the ring to one they can.

import {
  soundsAudible,
  type NotificationPreferences,
} from "../../../app/notifications/notificationPreferences";
import type { SoundPlayer } from "../../../app/notifications/notificationSounds";
import type { Notice } from "../../../app/notifications/notificationText";
import type { MessageCatalog } from "../../../i18n/types";
import type { ExperienceId } from "../../../shared/theme/experiences";

import type { DmCallNoticeKind, DmCallStage } from "./dmCallModel";

/** How often a ring's phrase starts again while a call comes in. */
export const RING_INTERVAL_MS = 3_000;
/** How often the ringback's phrase starts again while a call goes out. */
export const RINGBACK_INTERVAL_MS = 4_000;

type RingKind = "ring" | "ringback";

function ringKindOf(stage: DmCallStage | null): RingKind | null {
  switch (stage) {
    case "incoming":
      return "ring";
    case "calling":
    case "ringing":
      return "ringback";
    case "connecting":
    case "in_call":
    case null:
      return null;
  }
}

/** Whether a call's sounds can be heard: not silenced by Do Not Disturb, on, and not at zero. */
export function callSoundsAudible(preferences: NotificationPreferences): boolean {
  return !preferences.doNotDisturb && soundsAudible(preferences);
}

/** Whether a ring earns a system notification: allowed, not silenced, and the window unseen. */
export function incomingCallToast(
  preferences: NotificationPreferences,
  attended: boolean,
): boolean {
  return !preferences.doNotDisturb && preferences.desktop && !attended;
}

/** The system notification of a ring; the caller's name is left out when content is hidden. */
export function incomingCallNotice(
  text: MessageCatalog["calls"],
  name: string,
  showContent: boolean,
  video = false,
): Notice {
  return {
    title: video
      ? showContent ? text.notificationVideoTitle(name) : text.incomingVideoCall
      : showContent ? text.notificationTitle(name) : text.notificationTitleHidden,
    body: text.notificationBody,
  };
}

/** The words of a quiet notice (a toast) about a finished call with `name`. */
export function dmCallNoticeText(
  text: MessageCatalog["calls"],
  kind: DmCallNoticeKind,
  name: string,
  video = false,
): string {
  switch (kind) {
    case "busy_incoming":
      return text.noticeBusyIncoming(name);
    case "missed":
      return video ? text.noticeMissedVideo(name) : text.noticeMissed(name);
    case "no_answer":
      return text.noticeNoAnswer(name);
    case "declined":
      return text.noticeDeclined(name);
    case "declined_try_later":
      return text.noticeDeclinedTryLater(name);
    case "busy":
      return text.noticeBusy(name);
    case "unavailable":
      return text.noticeUnavailable(name);
    case "failed":
      return text.noticeFailed(name);
    case "answered_elsewhere":
      return text.noticeHandledElsewhere;
  }
}

export interface DmCallRingerDeps {
  player: SoundPlayer;
  /** Read at every play, so Do Not Disturb or a volume change reaches the next phrase. */
  preferences(): NotificationPreferences;
  experience(): ExperienceId;
  /** Calls `tick` every `ms` until the returned stop is called. */
  every(tick: () => void, ms: number): () => void;
}

export interface DmCallRinger {
  /**
   * Follows the call's stage: a ring while a call comes in, the ringback while one goes out,
   * silence otherwise (`null`: no call). The same sound going on (calling, then ringing) does
   * not start over.
   */
  follow(stage: DmCallStage | null): void;
  stop(): void;
}

export function createDmCallRinger(deps: DmCallRingerDeps): DmCallRinger {
  let sounding: RingKind | null = null;
  let stopLoop: (() => void) | null = null;

  function play(kind: RingKind) {
    const preferences = deps.preferences();
    if (!callSoundsAudible(preferences)) return;
    deps.player.play(kind, deps.experience(), preferences.volume);
  }

  function follow(stage: DmCallStage | null) {
    const kind = ringKindOf(stage);
    if (kind === sounding) return;
    stopLoop?.();
    stopLoop = null;
    sounding = kind;
    if (kind === null) return;
    play(kind);
    stopLoop = deps.every(
      () => play(kind),
      kind === "ring" ? RING_INTERVAL_MS : RINGBACK_INTERVAL_MS,
    );
  }

  return { follow, stop: () => follow(null) };
}
