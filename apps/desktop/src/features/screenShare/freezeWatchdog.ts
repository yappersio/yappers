// The freeze watchdog of one watch (owner finding #90): a picture that stands still while the
// sharer goes on is brought back without the person doing anything. Pure: the registry
// (`watchController.ts`) feeds it what came and what was drawn, and does what each step says.
//
// Two ways a picture stands still:
//   - `undrawn`: a frame came and neither it nor a later one is drawn. The decode side is stuck: a
//     decoder that answers nothing, a lost chain whose keyframe never came, a worker that stopped.
//     Each report names the frame drawn last, so an older picture drawn late never passes for the
//     newest: on a screen that then stands still, nothing else would tell.
//   - `silent`: no frame comes. That is also what a still screen looks like, so the host is asked
//     whether the sharer sent anything newer (`SubscriptionStatus.behind`) before it counts.
//
// What it does, in order: a keyframe, a second one, then the watch is made again -- a new
// subscription, decoder and canvas, which is what showing the window again did by hand. A keyframe
// that came and still drew nothing goes to the last step at once. Everything is bounded: two
// keyframes a freeze and two new watches a minute; past that, one keyframe every ten seconds.
//
// Some decoders show a frame only once the next one comes, so the last picture of a screen that
// stands still never shows. A keyframe does not cure that, it only pushes the one before it out:
// once a watch saw exactly this, its newest frame alone no longer counts.
//
// The decoder asks for its own keyframes the moment it loses the chain, and the host for the gaps it
// sees; this is for what they did not notice, or whose answer was lost.

/** How often a watch is looked at. */
export const FREEZE_TICK_MS = 500;
/** A frame came and the picture did not move on for this long. A still screen's one frame a second
 * is drawn and reported well inside it. */
export const UNDRAWN_FREEZE_MS = 1_500;
/** How many undrawn frames are kept; past it all but the first and the newer half go. */
const MAX_UNDRAWN = 256;
/** No frame came for this long: time to ask the host whether the sharer sent one. */
export const SILENT_FREEZE_MS = 2_000;
/** The time one step gets: a round trip, the sharer's limit of one keyframe a second, its way. */
export const FREEZE_STEP_MS = 2_000;
/** A keyframe that came this long ago and drew nothing will not draw. */
export const ANSWERED_GRACE_MS = 1_000;
/** The keyframes asked in one freeze before the watch is made again. */
export const FREEZE_KEYFRAMES = 2;
/** The time between keyframes once nothing else is left to try. */
export const SPENT_STEP_MS = 10_000;
/** How many watches are made again on their own within `REWATCH_WINDOW_MS`. */
export const MAX_FREEZE_REWATCHES = 2;
export const REWATCH_WINDOW_MS = 60_000;

export type FreezeLook = "fine" | "undrawn" | "silent";
export type FreezeStep = "wait" | "keyframe" | "rewatch";

/** What the host and the registry say at a step. */
export interface FreezeHost {
  /** The sharer placed this watch; while it is being placed or repaired the host is at work. */
  placed: boolean;
  /** The host knows no such watch any more. */
  gone: boolean;
  /** Another watch may be made again now. */
  mayRewatch: boolean;
}

/** A frame that came and was not drawn yet. */
interface Undrawn {
  timestampUs: number;
  at: number;
}

export interface FreezeWatchdog {
  /** A frame came. */
  received(frame: { keyframe: boolean; timestampUs: number }, now: number): void;
  /**
   * The picture moved on to the frame of `timestampUs`; frames that came after it still wait. How
   * long it stood still when that ends a freeze, else `null`.
   */
  drew(timestampUs: number | null, now: number): number | null;
  /** Nothing is expected to move: the stage is hidden, or the sharer's screen stands still. */
  rest(now: number): void;
  look(now: number): FreezeLook;
  /** The picture is frozen: what to do now. The first step starts the freeze. */
  step(now: number, host: FreezeHost): FreezeStep;
  /** A freeze is on. */
  frozen(): boolean;
  /** The frozen time and the freezes that began since the last take. */
  take(now: number): { frozenMs: number; frozenCount: number };
}

export function createFreezeWatchdog(startedAt: number): FreezeWatchdog {
  /** When the picture last moved on, or when pictures were first expected. */
  let drawnAt = startedAt;
  /** The frames newer than the picture, oldest first. */
  let undrawn: Undrawn[] = [];
  /** The decoder shows a frame only once the next one came: the newest one is not missing. */
  let holdsNewest = false;
  /** The keyframe that answered the last step, until a later frame is drawn. */
  let answer: { timestampUs: number; pushedOlderOut: boolean } | null = null;
  /** When the picture of the running freeze was drawn. */
  let frozenFrom: number | null = null;
  /** The frozen time before this moment is in `frozenMs` or was taken. */
  let countedTo = 0;
  let frozenMs = 0;
  let frozenCount = 0;
  let keyframes = 0;
  let steppedAt: number | null = null;
  let answeredAt: number | null = null;

  const thaw = (now: number): number | null => {
    const from = frozenFrom;
    if (from !== null) frozenMs += Math.max(0, now - countedTo);
    drawnAt = now;
    frozenFrom = null;
    keyframes = 0;
    steppedAt = null;
    answeredAt = null;
    return from === null ? null : now - from;
  };

  return {
    received({ keyframe, timestampUs }, now) {
      undrawn.push({ timestampUs, at: now });
      if (undrawn.length > MAX_UNDRAWN) undrawn.splice(1, undrawn.length >> 1);
      if (keyframe && steppedAt !== null && answeredAt === null) {
        answeredAt = now;
        answer = { timestampUs, pushedOlderOut: false };
      }
    },
    drew(timestampUs, now) {
      undrawn = timestampUs === null
        ? [] : undrawn.filter((frame) => frame.timestampUs > timestampUs);
      if (answer !== null) {
        if (timestampUs === null || timestampUs >= answer.timestampUs) answer = null;
        else answer.pushedOlderOut = true;
      }
      return thaw(now);
    },
    rest(now) {
      undrawn = [];
      answer = null;
      thaw(now);
    },
    look(now) {
      if (undrawn.length === 1 && answer?.pushedOlderOut === true &&
        undrawn[0]!.timestampUs === answer.timestampUs &&
        now - undrawn[0]!.at >= UNDRAWN_FREEZE_MS) {
        holdsNewest = true;
      }
      // With a decoder that holds its newest frame, the one before it is due when that one came.
      const due = undrawn[holdsNewest ? 1 : 0];
      if (due !== undefined) {
        return now - Math.max(due.at, drawnAt) >= UNDRAWN_FREEZE_MS ? "undrawn" : "fine";
      }
      return now - drawnAt >= SILENT_FREEZE_MS ? "silent" : "fine";
    },
    step(now, host) {
      if (frozenFrom === null) {
        frozenFrom = drawnAt;
        countedTo = drawnAt;
        frozenCount += 1;
      }
      const rewatch = host.mayRewatch && (host.placed || host.gone);
      if (host.gone) return rewatch ? "rewatch" : "wait";
      const unhelped = answeredAt !== null && now - answeredAt >= ANSWERED_GRACE_MS;
      if (unhelped && rewatch) return "rewatch";
      const waited = steppedAt === null ? Number.POSITIVE_INFINITY : now - steppedAt;
      if (waited < FREEZE_STEP_MS) return "wait";
      if (keyframes >= FREEZE_KEYFRAMES) {
        if (rewatch) return "rewatch";
        if (waited < SPENT_STEP_MS) return "wait";
      }
      keyframes += 1;
      steppedAt = now;
      answeredAt = null;
      return "keyframe";
    },
    frozen: () => frozenFrom !== null,
    take(now) {
      if (frozenFrom !== null) {
        frozenMs += Math.max(0, now - countedTo);
        countedTo = now;
      }
      const taken = { frozenMs: Math.round(frozenMs), frozenCount };
      frozenMs = 0;
      frozenCount = 0;
      return taken;
    },
  };
}
