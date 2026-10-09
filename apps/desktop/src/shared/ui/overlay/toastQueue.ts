// The toast deck's model (design-system 7.6), pure: showing (with dedupe),
// updating, dismissing, the timing rules, pausing, the next expiry, and the
// collapsed and expanded deck geometry. `toast.ts` drives it with one timer.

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
}

export interface ToastRecord {
  id: string;
  options: ToastOptions;
  /** How many times the dedupe key was shown. */
  count: number;
  /** Milliseconds left on the timer; null for persistent toasts. */
  remaining: number | null;
  /** When the timer last started running (`performance.now()`), null while paused. */
  runningSince: number | null;
  /** Leaving: the host plays the exit, then removes it. */
  closing: boolean;
}

export interface ToastDeckState {
  toasts: readonly ToastRecord[];
  paused: boolean;
}

export const EMPTY_DECK: ToastDeckState = { toasts: [], paused: false };

/** At most this many toasts are visible; older ones wait (design-system 7.6). */
export const MAX_VISIBLE_TOASTS = 3;

// Timing rules of design-system 7.6 (logic timers).
const SHORT_BASE_MS = 4_000;
const PER_CHARACTER_MS = 50;
const SHORT_MAX_MS = 9_000;
const WARNING_MS = 8_000;
const ACTION_MIN_MS = 8_000;

/** How long a toast stays: info and positive by length, warning 8 s, danger and progress until resolved. */
export function toastDuration(options: ToastOptions): number | "persistent" {
  if (options.duration !== undefined) return options.duration;
  let duration: number | "persistent";
  switch (options.tone) {
    case "danger":
    case "progress":
      return "persistent";
    case "warning":
      duration = WARNING_MS;
      break;
    case "info":
    case "positive": {
      const characters = options.title.length + (options.description?.length ?? 0);
      duration = Math.min(SHORT_MAX_MS, SHORT_BASE_MS + PER_CHARACTER_MS * characters);
      break;
    }
  }
  return options.action === undefined ? duration : Math.max(duration, ACTION_MIN_MS);
}

function timerFor(options: ToastOptions, paused: boolean, now: number): Pick<ToastRecord, "remaining" | "runningSince"> {
  const duration = toastDuration(options);
  if (duration === "persistent") return { remaining: null, runningSince: null };
  return { remaining: duration, runningSince: paused ? null : now };
}

/** Shows a toast, or refreshes the open one with the same dedupe key. Returns the id shown. */
export function showToast(
  state: ToastDeckState,
  id: string,
  options: ToastOptions,
  now: number,
): { state: ToastDeckState; id: string } {
  const existing =
    options.dedupeKey === undefined
      ? undefined
      : state.toasts.find((toast) => !toast.closing && toast.options.dedupeKey === options.dedupeKey);
  if (existing !== undefined) {
    const refreshed: ToastRecord = {
      ...existing,
      options,
      count: existing.count + 1,
      ...timerFor(options, state.paused, now),
    };
    return {
      id: existing.id,
      state: { ...state, toasts: [...state.toasts.filter((toast) => toast !== existing), refreshed] },
    };
  }
  const record: ToastRecord = { id, options, count: 1, closing: false, ...timerFor(options, state.paused, now) };
  return { id, state: { ...state, toasts: [...state.toasts, record] } };
}

/** Changes a shown toast; a new tone or duration restarts its timer. Unknown and leaving ids are ignored. */
export function updateToast(
  state: ToastDeckState,
  id: string,
  patch: Partial<ToastOptions>,
  now: number,
): ToastDeckState {
  return {
    ...state,
    toasts: state.toasts.map((toast) => {
      if (toast.id !== id || toast.closing) return toast;
      const options = { ...toast.options, ...patch };
      const retime = patch.tone !== undefined || patch.duration !== undefined;
      return retime ? { ...toast, options, ...timerFor(options, state.paused, now) } : { ...toast, options };
    }),
  };
}

/** Starts a toast's exit. */
export function dismissToast(state: ToastDeckState, id: string): ToastDeckState {
  return {
    ...state,
    toasts: state.toasts.map((toast) => (toast.id === id && !toast.closing ? { ...toast, closing: true } : toast)),
  };
}

/** Drops a toast whose exit has played. */
export function removeToast(state: ToastDeckState, id: string): ToastDeckState {
  return { ...state, toasts: state.toasts.filter((toast) => toast.id !== id) };
}

/** Stops every timer, keeping what is left (hover, focus within, hidden window, blur, open modal). */
export function pauseToasts(state: ToastDeckState, now: number): ToastDeckState {
  if (state.paused) return state;
  return {
    paused: true,
    toasts: state.toasts.map((toast) =>
      toast.remaining === null || toast.runningSince === null
        ? toast
        : { ...toast, remaining: Math.max(0, toast.remaining - (now - toast.runningSince)), runningSince: null },
    ),
  };
}

export function resumeToasts(state: ToastDeckState, now: number): ToastDeckState {
  if (!state.paused) return state;
  return {
    paused: false,
    toasts: state.toasts.map((toast) => (toast.remaining === null ? toast : { ...toast, runningSince: now })),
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
