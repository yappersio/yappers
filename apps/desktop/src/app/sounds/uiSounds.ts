// Interface sounds (test round 1, T47): the short cues that answer the person's own actions --
// joining a call, muting, reacting, creating and deleting, toasts, travelling to a Space, menus
// opening -- played with cuelume's engine (`cuelume/`, vendored so it shares the notification
// player's audio context and its suspend-after-silence rule). They add feedback and never replace
// a notification sound (`notificationSounds.ts`), which announces what happened to the person.
//
// `uiSound(event)` is the one call every place makes, on the success path of its action. The
// look picks the material (cuelume's theme) at the moment a cue plays, so a look switch is heard
// from the next cue on. Cues are silent while interface sounds are off, while the app is locked
// and while the window is hidden; Do Not Disturb leaves them on, as they answer the person's own
// actions. Several pieces of news in one moment make one sound, the most important: a cue less
// important than the one played a moment ago is dropped (a dialog closing after the deletion
// that closed it), the same cue never restarts within a few ticks of itself (four invites made at
// once), and a layer that closes the moment it opened (a strict-mode remount) is heard opening
// only.

import { appLockCovers } from "../../features/lock/appLockStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { ExperienceId } from "../../shared/theme/experiences";
import {
  soundPlayer,
  volumeLevel,
  type SharedSoundPlayer,
} from "../notifications/notificationSounds";
import { createCueEngine, type CueEngine } from "./cuelume/engine";
import type { CueName, Emphasis } from "./cuelume/recipes";
import type { Direction } from "./cuelume/shape";
import type { ThemeName } from "./cuelume/themes";
import { uiSoundPreferencesStore, type UISoundPreferences } from "./uiSoundPreferences";

/** What the person's action was; each has one cue (`EVENT_MAP`). */
export type UISoundEvent =
  /** A voice channel joined, or a call started or answered. */
  | "callJoin"
  /** A voice channel left, or a call hung up. */
  | "callLeave"
  /** Mute, deafen or push-to-talk switched on. */
  | "toggleOn"
  /** Mute, deafen or push-to-talk switched off. */
  | "toggleOff"
  | "reactionAdd"
  | "reactionRemove"
  /** A Space, channel, category, role or invite created. */
  | "created"
  /** A Space, channel, category, message, role, device or friend deleted. */
  | "deleted"
  /** A confirmation opened. */
  | "confirmOpen"
  | "errorToast"
  /** A saved setting, or a success toast. */
  | "successToast"
  | "travelForward"
  | "travelBack"
  | "friendRequestSent"
  | "friendRequestAccepted"
  /** An upload or a download finished. */
  | "transferDone"
  /** A menu, popover, dialog or sheet opened. */
  | "layerOpen"
  | "layerClose"
  /** A button clicked; heard only with click sounds on. */
  | "click";

interface EventCue {
  cue: CueName;
  emphasis: Emphasis;
  direction?: Direction;
  /** Higher wins when several events come in one moment (see the header). */
  priority: number;
}

/** Each event's cue, emphasis and direction. No sound for typing, loading or counts. */
export const EVENT_MAP: Readonly<Record<UISoundEvent, EventCue>> = {
  callJoin: { cue: "open", emphasis: "normal", priority: 3 },
  callLeave: { cue: "close", emphasis: "normal", priority: 3 },
  toggleOn: { cue: "toggle", emphasis: "subtle", direction: "forward", priority: 2 },
  toggleOff: { cue: "toggle", emphasis: "subtle", direction: "back", priority: 2 },
  reactionAdd: { cue: "select", emphasis: "subtle", direction: "forward", priority: 2 },
  reactionRemove: { cue: "select", emphasis: "subtle", direction: "back", priority: 2 },
  created: { cue: "success", emphasis: "normal", priority: 3 },
  deleted: { cue: "close", emphasis: "strong", priority: 3 },
  confirmOpen: { cue: "warning", emphasis: "subtle", priority: 2 },
  errorToast: { cue: "error", emphasis: "normal", priority: 4 },
  successToast: { cue: "success", emphasis: "subtle", priority: 2 },
  travelForward: { cue: "navigate", emphasis: "subtle", direction: "forward", priority: 2 },
  travelBack: { cue: "navigate", emphasis: "subtle", direction: "back", priority: 2 },
  friendRequestSent: { cue: "success", emphasis: "subtle", priority: 3 },
  friendRequestAccepted: { cue: "success", emphasis: "normal", priority: 3 },
  transferDone: { cue: "ready", emphasis: "subtle", priority: 2 },
  layerOpen: { cue: "open", emphasis: "subtle", priority: 1 },
  layerClose: { cue: "close", emphasis: "subtle", priority: 1 },
  click: { cue: "tap", emphasis: "subtle", priority: 0 },
};

/**
 * Each look's material. Night and Lens are the two precise, mechanical looks (mech); Pixel is
 * the playful one (bubble); Relay's switchgear is a press; Sky and Horizon keep the warm
 * default (glass, wood and air).
 */
export const EXPERIENCE_TO_THEME: Readonly<Record<ExperienceId, ThemeName>> = {
  sky: "default",
  night: "mech",
  lens: "mech",
  horizon: "default",
  pixel: "bubble",
  relay: "press",
  terminal: "mech",
};

/**
 * cuelume's cues are made for a quiet page: at the same slider they sit 20 to 40 dB under the
 * notification sounds (A-weighted, over their loudest 30 ms, rendered offline in Edge 154), and a
 * toggle or a reaction hardly rises above the noise of a room. This lifts every cue by 12 dB, so
 * a joined call or a created item sits about 8 dB under a message notification, a tick is heard,
 * and the limiter behind every cue keeps the top of the slider clean.
 */
export const CUE_GAIN = 4;

/** A cue less important than the one played less than this ago is dropped. */
export const SETTLE_MS = 250;
/** The same event never restarts within this. */
export const REPEAT_MS = 100;
/** A layer closing within this of opening is a flicker, not a person: only the open is heard. */
export const FLICKER_MS = 30;

export interface UISoundsDeps {
  player: Pick<SharedSoundPlayer, "withContext">;
  engine: CueEngine;
  preferences(): UISoundPreferences;
  /** The look's experience, read when a cue plays. */
  experience(): ExperienceId;
  windowHidden(): boolean;
  appLocked(): boolean;
  /** Whether the person has touched the page yet: a browser starts audio only after that. */
  userActive(): boolean;
  /** Milliseconds on a monotonic clock. */
  now(): number;
}

export interface UISounds {
  play(event: UISoundEvent): void;
}

export function createUISounds(deps: UISoundsDeps): UISounds {
  let last: { event: UISoundEvent; at: number } | null = null;
  return {
    play(event) {
      const preferences = deps.preferences();
      if (!preferences.uiSounds || preferences.volume === 0) return;
      if (event === "click" && !preferences.clickSounds) return;
      if (deps.windowHidden() || deps.appLocked() || !deps.userActive()) return;
      const at = deps.now();
      const mapped = EVENT_MAP[event];
      if (last !== null) {
        const since = at - last.at;
        if (event === last.event && since < REPEAT_MS) return;
        if (since < SETTLE_MS && mapped.priority < EVENT_MAP[last.event].priority) return;
        if (event === "layerClose" && last.event === "layerOpen" && since < FLICKER_MS) return;
      }
      const options = {
        theme: EXPERIENCE_TO_THEME[deps.experience()],
        emphasis: mapped.emphasis,
        direction: mapped.direction,
        volume: volumeLevel(preferences.volume) * CUE_GAIN,
      };
      try {
        const render = (context: Parameters<CueEngine["render"]>[0]) =>
          deps.engine.render(context, mapped.cue, options);
        if (deps.player.withContext(render)) last = { event, at };
      } catch {
        // A cue is never worth a failed action: a context that refuses a node stays silent.
      }
    },
  };
}

const sounds = createUISounds({
  player: soundPlayer,
  engine: createCueEngine(),
  preferences: () => uiSoundPreferencesStore.getState().preferences,
  experience: () => appliedAppearanceStore.getState().effective.experience,
  windowHidden: () => typeof document !== "undefined" && document.visibilityState === "hidden",
  appLocked: () => appLockCovers(),
  userActive: () =>
    typeof navigator === "undefined" || navigator.userActivation?.hasBeenActive !== false,
  now: () => performance.now(),
});

/** Plays the cue of `event`, unless interface sounds are off, or the app is locked or hidden. */
export function uiSound(event: UISoundEvent): void {
  sounds.play(event);
}
