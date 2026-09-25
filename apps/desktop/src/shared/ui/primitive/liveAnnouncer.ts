// The app's one live announcer (design-system 6.45): a polite and an
// assertive channel, deduplicated within 1 second. This module is a
// framework-agnostic service (no React import) so non-component callers --
// P1A's experience switch, P1D's portal engine -- can call `announceMessage`
// directly; `HubLiveRegion.tsx` is the thin React binding (the view and the
// `useLiveAnnouncer()` hook).
//
// Nothing here ever throws. Before any `HubLiveRegion` has mounted (a test,
// a gallery section, or simply app boot order), announcements queue instead
// of being dropped, bounded to the last `LIVE_ANNOUNCER_QUEUE_LIMIT`
// messages, and flush into the channels the moment the first region mounts.
//
// Every accepted write bumps its channel's id, and the region keys its text
// node by that id, so the same words announced again after the dedup window
// still mutate the live region and are spoken again. A channel clears itself
// `LIVE_ANNOUNCER_CLEAR_MS` after its last write, so stale text never lingers
// in browse mode (one timer per channel, only while it holds text).

import { createStore } from "zustand/vanilla";

export type AnnouncePriority = "polite" | "assertive";

export interface AnnounceOptions {
  /** Default "polite". */
  politeness?: AnnouncePriority;
  /** Defaults to the message text itself: two calls with the same key within 1s collapse into one. */
  dedupeKey?: string;
}

export interface PendingAnnouncement {
  readonly priority: AnnouncePriority;
  readonly message: string;
  readonly dedupeKey: string;
}

export interface LiveAnnouncerState {
  readonly polite: string;
  readonly assertive: string;
  /** Bumped on every accepted polite write; the region keys its text node by it. */
  readonly politeId: number;
  /** Bumped on every accepted assertive write. */
  readonly assertiveId: number;
  /** `"<priority>:<dedupeKey>"` -> the last time it was announced, for the dedup window. */
  readonly recent: ReadonlyMap<string, number>;
  /** Announcements made before any region had mounted, oldest first, capped at `LIVE_ANNOUNCER_QUEUE_LIMIT`. */
  readonly pending: readonly PendingAnnouncement[];
}

export const LIVE_ANNOUNCER_DEDUP_MS = 1000;
export const LIVE_ANNOUNCER_QUEUE_LIMIT = 5;
/** How long an announcement stays readable in its region before the channel clears. */
export const LIVE_ANNOUNCER_CLEAR_MS = 5000;

export const INITIAL_LIVE_ANNOUNCER_STATE: LiveAnnouncerState = {
  polite: "",
  assertive: "",
  politeId: 0,
  assertiveId: 0,
  recent: new Map(),
  pending: [],
};

function pruneRecent(recent: ReadonlyMap<string, number>, now: number): Map<string, number> {
  const next = new Map<string, number>();
  for (const [key, at] of recent) {
    if (now - at < LIVE_ANNOUNCER_DEDUP_MS) next.set(key, at);
  }
  return next;
}

/**
 * The pure reducer: returns the next state, or `state` itself (by
 * reference) for a blank message or one deduplicated within the window.
 * `hasRegion` false queues instead of writing a channel; the same words on
 * the *other* channel are never deduplicated against each other (an
 * assertive interruption always fires even if just said politely).
 */
export function announce(
  state: LiveAnnouncerState,
  pending: PendingAnnouncement,
  now: number,
  hasRegion: boolean,
): LiveAnnouncerState {
  const message = pending.message.trim();
  if (message.length === 0) return state;
  const key = `${pending.priority}:${pending.dedupeKey}`;
  const last = state.recent.get(key);
  if (last !== undefined && now - last < LIVE_ANNOUNCER_DEDUP_MS) return state;

  const recent = pruneRecent(state.recent, now);
  recent.set(key, now);

  if (!hasRegion) {
    const nextPending = [...state.pending, { ...pending, message }].slice(-LIVE_ANNOUNCER_QUEUE_LIMIT);
    return { ...state, recent, pending: nextPending };
  }
  const polite = pending.priority === "polite";
  return {
    polite: polite ? message : state.polite,
    assertive: polite ? state.assertive : message,
    politeId: polite ? state.politeId + 1 : state.politeId,
    assertiveId: polite ? state.assertiveId : state.assertiveId + 1,
    recent,
    pending: state.pending,
  };
}

/** Pure: applies every queued announcement to its channel (last message per channel wins) and empties the queue. */
export function flushPending(state: LiveAnnouncerState): LiveAnnouncerState {
  if (state.pending.length === 0) return state;
  let { polite, assertive, politeId, assertiveId } = state;
  for (const item of state.pending) {
    if (item.priority === "polite") {
      polite = item.message;
      politeId += 1;
    } else {
      assertive = item.message;
      assertiveId += 1;
    }
  }
  return { ...state, polite, assertive, politeId, assertiveId, pending: [] };
}

/**
 * Pure: clears one channel if it still holds write `id` (a newer write keeps
 * its own text and its own clear timer); otherwise returns `state` itself.
 */
export function clearAnnouncement(state: LiveAnnouncerState, priority: AnnouncePriority, id: number): LiveAnnouncerState {
  if (priority === "polite") {
    return state.politeId === id && state.polite !== "" ? { ...state, polite: "" } : state;
  }
  return state.assertiveId === id && state.assertive !== "" ? { ...state, assertive: "" } : state;
}

/** Clears both visible channels (a route change, for example); never touches dedup history or the queue. */
export function clearLiveAnnouncements(state: LiveAnnouncerState): LiveAnnouncerState {
  if (state.polite === "" && state.assertive === "") return state;
  return { ...state, polite: "", assertive: "" };
}

// ---------------------------------------------------------------------------
// The module-level service. A plain zustand vanilla store, exactly like
// P1A's `appearanceStore`: read and written from anywhere with `getState` /
// `setState`, and subscribed to by React with `useStore` (no Context, so a
// non-component caller never needs a provider in scope).

interface LiveAnnouncerStoreState extends LiveAnnouncerState {
  /** How many `HubLiveRegion` instances are currently mounted. */
  regionCount: number;
}

export const liveAnnouncerStore = createStore<LiveAnnouncerStoreState>(() => ({
  ...INITIAL_LIVE_ANNOUNCER_STATE,
  regionCount: 0,
}));

let warnedNoRegion = false;
const clearTimers: Record<AnnouncePriority, ReturnType<typeof setTimeout> | null> = { polite: null, assertive: null };

/** (Re)arms the clear timer of every channel written since `before`. */
function scheduleClears(before: LiveAnnouncerState): void {
  const after = liveAnnouncerStore.getState();
  for (const priority of ["polite", "assertive"] as const) {
    const id = priority === "polite" ? after.politeId : after.assertiveId;
    const previousId = priority === "polite" ? before.politeId : before.assertiveId;
    if (id === previousId) continue;
    const pending = clearTimers[priority];
    if (pending !== null) clearTimeout(pending);
    clearTimers[priority] = setTimeout(() => {
      clearTimers[priority] = null;
      liveAnnouncerStore.setState((current) => ({ ...current, ...clearAnnouncement(current, priority, id) }));
    }, LIVE_ANNOUNCER_CLEAR_MS);
  }
}

function warnOnceIfNoRegion(): void {
  if (warnedNoRegion) return;
  const isDev = typeof import.meta !== "undefined" && import.meta.env?.DEV === true;
  if (!isDev) return;
  warnedNoRegion = true;
  // eslint-disable-next-line no-console -- an intentional, one-time development diagnostic.
  console.warn(
    "[hub] announce() called before any HubLiveRegion had mounted; queuing up to the last " +
      `${LIVE_ANNOUNCER_QUEUE_LIMIT} announcements until one does (design-system 6.45).`,
  );
}

/**
 * Announces `message` politely (default) or assertively, deduplicated
 * within 1 second by `dedupeKey` (default: `message` itself). Safe to call
 * from anywhere -- a React event handler, a plain module, a worker's main-
 * thread caller -- and never throws, even before any `HubLiveRegion` exists.
 */
export function announceMessage(message: string, options: AnnounceOptions = {}): void {
  const pending: PendingAnnouncement = {
    priority: options.politeness ?? "polite",
    message,
    dedupeKey: options.dedupeKey ?? message,
  };
  const before = liveAnnouncerStore.getState();
  liveAnnouncerStore.setState((current) => {
    const hasRegion = current.regionCount > 0;
    if (!hasRegion) warnOnceIfNoRegion();
    return { ...current, ...announce(current, pending, Date.now(), hasRegion) };
  });
  scheduleClears(before);
}

/**
 * Registers one mounted `HubLiveRegion`; flushes the queue the moment the
 * first one appears. Returns the unregister function (call it on unmount).
 */
export function registerLiveRegion(): () => void {
  const wasEmpty = liveAnnouncerStore.getState().regionCount === 0;
  liveAnnouncerStore.setState((current) => ({ ...current, regionCount: current.regionCount + 1 }));
  if (wasEmpty) {
    const before = liveAnnouncerStore.getState();
    liveAnnouncerStore.setState((current) => ({ ...current, ...flushPending(current) }));
    scheduleClears(before);
  }
  return () => {
    liveAnnouncerStore.setState((current) => ({ ...current, regionCount: Math.max(0, current.regionCount - 1) }));
  };
}

/** Test-only: resets the service to its initial state (a fresh store per test avoids this in most cases). */
export function resetLiveAnnouncerForTests(): void {
  for (const priority of ["polite", "assertive"] as const) {
    const pending = clearTimers[priority];
    if (pending !== null) clearTimeout(pending);
    clearTimers[priority] = null;
  }
  liveAnnouncerStore.setState({ ...INITIAL_LIVE_ANNOUNCER_STATE, regionCount: 0 }, true);
  warnedNoRegion = false;
}
