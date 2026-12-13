// Stick-to-bottom controller of `HubTimeline` (design-system 6.46), as pure
// transitions. The timeline is pinned while the reader's last scroll ended
// within 24 px of the bottom; while pinned, every resize of the viewport or
// the content puts the newest message back in view inside the
// ResizeObserver callback (before paint). Unpinned appends leave the reader
// where they are and count towards the jump pill.
//
// Only the reader unpins: a scroll event unpins when it moved up (scrollTop
// decreased) and ended farther than the threshold, and the reader was
// scrolling (`byReader`: a wheel, touch, pointer or navigation key just
// before). Content growth and the timeline's own writes never decrease
// scrollTop; content that shrinks under a pinned reader does -- a group
// re-keyed by an older page starts at its placeholder height and clamps the
// scroll position -- and that must not read as the reader leaving the newest.

export const PIN_THRESHOLD_PX = 24;

export interface ScrollMetrics {
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
}

export interface StickState {
  pinned: boolean;
  /** scrollTop at the previous scroll event. */
  lastTop: number;
  /** Messages from others appended while unpinned: the jump pill's count. */
  unseen: number;
}

export const INITIAL_STICK: StickState = { pinned: true, lastTop: 0, unseen: 0 };

export function distanceFromBottom(metrics: ScrollMetrics): number {
  return Math.max(0, metrics.scrollHeight - metrics.clientHeight - metrics.scrollTop);
}

/** The scrollTop that shows the newest message. */
export function bottomTop(metrics: ScrollMetrics): number {
  return Math.max(0, metrics.scrollHeight - metrics.clientHeight);
}

export function stickOnScroll(state: StickState, metrics: ScrollMetrics, byReader = true): StickState {
  if (byReader && distanceFromBottom(metrics) <= PIN_THRESHOLD_PX) {
    return { pinned: true, lastTop: metrics.scrollTop, unseen: 0 };
  }
  const movedUp = byReader && metrics.scrollTop < state.lastTop - 0.5;
  return { pinned: state.pinned && !movedUp, lastTop: metrics.scrollTop, unseen: state.unseen };
}

/** After a resize: the scrollTop to write while pinned, or null to leave the reader alone. */
export function stickOnResize(state: StickState, metrics: ScrollMetrics): number | null {
  if (!state.pinned) return null;
  const target = bottomTop(metrics);
  return Math.abs(target - metrics.scrollTop) < 0.5 ? null : target;
}

export interface TailGrowth {
  /** Messages by other people appended at the newest end. */
  fromOthers: number;
  /** An own message was appended (a send from this device). */
  own: boolean;
}

export interface AppendResult {
  state: StickState;
  /** Scroll to the newest message now. */
  follow: boolean;
}

/**
 * New messages at the newest end. An own send follows to the bottom (the
 * reader just wrote it); others' messages follow only while pinned and
 * otherwise raise the jump pill's count.
 */
export function stickOnAppend(state: StickState, growth: TailGrowth): AppendResult {
  if (growth.own) return { state: { ...state, pinned: true, unseen: 0 }, follow: true };
  if (state.pinned) return { state, follow: growth.fromOthers > 0 };
  return { state: { ...state, unseen: state.unseen + growth.fromOthers }, follow: false };
}

/** The reader asked for the newest message (the jump pill). */
export function stickToNewest(state: StickState): StickState {
  return { ...state, pinned: true, unseen: 0 };
}

/** The timeline scrolls away on purpose (a jump to a message): stop following. */
export function stickRelease(state: StickState): StickState {
  return { ...state, pinned: false };
}

// ---------------------------------------------------------------------------
// Tail growth: what arrived at the newest end between two renders.

/** The newest group as the previous render saw it. */
export interface TailMark {
  key: string;
  count: number;
}

export interface TailAccessors<G> {
  keyOf(group: G): string;
  countOf(group: G): number;
  isOwn(group: G): boolean;
}

export function tailMark<G>(groups: readonly G[], accessors: TailAccessors<G>): TailMark | null {
  const last = groups[groups.length - 1];
  return last === undefined ? null : { key: accessors.keyOf(last), count: accessors.countOf(last) };
}

/**
 * Compares the new groups with the previous tail. Prepends (older pages)
 * never count; an unknown previous tail (a new channel, a reset) counts as
 * no growth.
 */
export function tailGrowth<G>(
  previous: TailMark | null,
  groups: readonly G[],
  accessors: TailAccessors<G>,
): TailGrowth {
  const none: TailGrowth = { fromOthers: 0, own: false };
  if (previous === null) return none;
  let index = groups.length - 1;
  while (index >= 0 && accessors.keyOf(groups[index]) !== previous.key) index -= 1;
  if (index < 0) return none;
  let fromOthers = 0;
  let own = false;
  for (let at = index; at < groups.length; at += 1) {
    const group = groups[at];
    const added = accessors.countOf(group) - (at === index ? previous.count : 0);
    if (added <= 0) continue;
    if (accessors.isOwn(group)) own = true;
    else fromOthers += added;
  }
  return { fromOthers, own };
}
