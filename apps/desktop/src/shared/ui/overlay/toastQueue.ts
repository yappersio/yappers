// The toast deck's model (design-system 7.6), pure: showing (identical toasts
// collapse into one), updating, dismissing, the timing rule (every toast closes
// after two seconds; only the pointer over a toast pauses its timer), the next
// expiry, and the collapsed and expanded deck geometry. `toast.ts` drives it
// with one timer.

export type ToastTone = "info" | "positive" | "warning" | "danger" | "progress";

export interface ToastAction {
  label: string;
  /** Waiting without removing or disabling the focused action element. */
  busy?: boolean;
  onAction(): void;
}

export interface ToastOptions {
  tone: ToastTone;
  title: string;
  description?: string;
  action?: ToastAction;
  /** Milliseconds, or `"persistent"` (until dismissed or resolved); by default from the tone. */
  duration?: number | "persistent";
  /** A second toast with this key updates the first, restarts its timer and counts up ("\u00d72"). */
  dedupeKey?: string;
  /** Who raised it (a feature or a store); informational. */
  owner?: string;
  /** Called when the toast is dismissed by the user or by its timer (not by `toast.dismiss`). */
  onDismiss?(): void;
  /**
   * Called only when the person closes the toast (its close button, Escape, a swipe), before
   * `onDismiss`: a request's toast reads that as its No.
   */
  onClose?(): void;
  /** The close button's accessible name when it means more than closing (a request's Decline). */
  closeLabel?: string;
}

export interface ToastRecord {
  id: string;
  options: ToastOptions;
  /** How many times the dedupe key was shown. */
  count: number;
  /** Milliseconds left on the timer; null for persistent toasts. */
  remaining: number | null;
  /** The pointer is over this toast: its timer is paused. */
  hovered: boolean;
  /** When the timer last started running (`performance.now()`), null while paused. */
  runningSince: number | null;
  /** Leaving: the host plays the exit, then removes it. */
  closing: boolean;
}

export interface ToastDeckState {
  toasts: readonly ToastRecord[];
}

export const EMPTY_DECK: ToastDeckState = { toasts: [] };

/** At most this many toasts are visible; older ones wait (design-system 7.6). */
export const MAX_VISIBLE_TOASTS = 3;

/** Every toast closes after this long (owner decision, 2026-11-05). */
export const TOAST_DURATION_MS = 2_000;

/**
 * How long a toast stays: two seconds, whatever its tone or actions. A progress toast stays until
 * its work settles (the outcome then closes after two seconds); `"persistent"` is for a toast
 * that carries a decision the user must make.
 */
export function toastDuration(options: ToastOptions): number | "persistent" {
  if (options.duration !== undefined) return options.duration;
  return options.tone === "progress" ? "persistent" : TOAST_DURATION_MS;
}

function timerFor(
  options: ToastOptions,
  hovered: boolean,
  now: number,
): Pick<ToastRecord, "remaining" | "runningSince"> {
  const duration = toastDuration(options);
  if (duration === "persistent") return { remaining: null, runningSince: null };
  return { remaining: duration, runningSince: hovered ? null : now };
}

/** Two toasts say the same thing: one key, or one tone, title and description. */
function sameToast(left: ToastOptions, right: ToastOptions): boolean {
  if (left.dedupeKey !== undefined && left.dedupeKey === right.dedupeKey) return true;
  // A progress toast follows its own work, so two of them stay two.
  return (
    left.tone !== "progress" &&
    left.tone === right.tone &&
    left.title === right.title &&
    left.description === right.description
  );
}

/** Shows a toast, or refreshes the open one with the same dedupe key. Returns the id shown. */
export function showToast(
  state: ToastDeckState,
  id: string,
  options: ToastOptions,
  now: number,
): { state: ToastDeckState; id: string } {
  const existing = state.toasts.find((toast) => !toast.closing && sameToast(toast.options, options));
  if (existing !== undefined) {
    const refreshed: ToastRecord = {
      ...existing,
      options,
      count: existing.count + 1,
      ...timerFor(options, existing.hovered, now),
    };
    return {
      id: existing.id,
      state: { toasts: [...state.toasts.filter((toast) => toast !== existing), refreshed] },
    };
  }
  const record: ToastRecord = {
    id,
    options,
    count: 1,
    closing: false,
    hovered: false,
    ...timerFor(options, false, now),
  };
  return { id, state: { toasts: [...state.toasts, record] } };
}

/** Changes a shown toast; a new tone or duration restarts its timer. Unknown and leaving ids are ignored. */
export function updateToast(
  state: ToastDeckState,
  id: string,
  patch: Partial<ToastOptions>,
  now: number,
): ToastDeckState {
  return {
    toasts: state.toasts.map((toast) => {
      if (toast.id !== id || toast.closing) return toast;
      const options = { ...toast.options, ...patch };
      // Only a changed tone or duration restarts the timer: a refresh with the same words must not.
      const retime =
        (patch.tone !== undefined && patch.tone !== toast.options.tone) ||
        (patch.duration !== undefined && patch.duration !== toast.options.duration);
      return retime ? { ...toast, options, ...timerFor(options, toast.hovered, now) } : { ...toast, options };
    }),
  };
}

/** Starts a toast's exit. */
export function dismissToast(state: ToastDeckState, id: string): ToastDeckState {
  return {
    toasts: state.toasts.map((toast) => (toast.id === id && !toast.closing ? { ...toast, closing: true } : toast)),
  };
}

/** Drops a toast whose exit has played. */
export function removeToast(state: ToastDeckState, id: string): ToastDeckState {
  return { toasts: state.toasts.filter((toast) => toast.id !== id) };
}

/**
 * The pointer enters or leaves one toast: while it is over, that toast's timer stops, keeping what
 * is left; nothing else pauses a timer.
 */
export function hoverToast(state: ToastDeckState, id: string, hovered: boolean, now: number): ToastDeckState {
  return {
    toasts: state.toasts.map((toast) => {
      if (toast.id !== id || toast.hovered === hovered) return toast;
      if (toast.remaining === null) return { ...toast, hovered };
      if (hovered) {
        const left =
          toast.runningSince === null ? toast.remaining : Math.max(0, toast.remaining - (now - toast.runningSince));
        return { ...toast, hovered, remaining: left, runningSince: null };
      }
      return { ...toast, hovered, runningSince: now };
    }),
  };
}

/** When the next running timer ends; null when nothing runs. */
export function nextExpiry(state: ToastDeckState): number | null {
  let earliest: number | null = null;
  for (const toast of state.toasts) {
    if (toast.closing || toast.remaining === null || toast.runningSince === null) continue;
    const at = toast.runningSince + toast.remaining;
    if (earliest === null || at < earliest) earliest = at;
  }
  return earliest;
}

/** Starts the exit of every toast whose timer ran out; returns them too (their `onDismiss` runs). */
export function expireToasts(state: ToastDeckState, now: number): { state: ToastDeckState; expired: ToastRecord[] } {
  const expired = state.toasts.filter(
    (toast) =>
      !toast.closing && toast.remaining !== null && toast.runningSince !== null && toast.runningSince + toast.remaining <= now,
  );
  if (expired.length === 0) return { state, expired };
  let next = state;
  for (const toast of expired) next = dismissToast(next, toast.id);
  return { state: next, expired };
}

/** The toasts on screen, newest first: at most three that are not leaving, plus the ones leaving among them. */
export function visibleToasts(state: ToastDeckState): ToastRecord[] {
  const shown: ToastRecord[] = [];
  let staying = 0;
  for (const toast of [...state.toasts].reverse()) {
    if (toast.closing) {
      shown.push(toast);
      continue;
    }
    if (staying >= MAX_VISIBLE_TOASTS) continue;
    staying += 1;
    shown.push(toast);
  }
  return shown;
}

/** Collapsed: the newest fully, the others 8 px up and 4 % smaller per step. */
export const DECK_STEP_PX = 8;
export const DECK_SCALE_STEP = 0.04;
/** Expanded deck gap between toasts. */
export const DECK_GAP_PX = 8;

/**
 * The transform of the toast at `index` (0 = newest, nearest the edge): the
 * collapsed deck stacks behind the newest; the expanded deck stands every
 * toast above the previous one, from heights measured once per toast.
 */
export function deckTransform(
  index: number,
  expanded: boolean,
  heights: readonly number[],
): { y: number; scale: number } {
  if (!expanded) return { y: -DECK_STEP_PX * index, scale: 1 - DECK_SCALE_STEP * index };
  let y = 0;
  for (let step = 0; step < index; step += 1) y -= (heights[step] ?? 0) + DECK_GAP_PX;
  return { y, scale: 1 };
}
