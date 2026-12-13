// Windowing policy of `HubTimeline` (design-system 6.46), independent of the
// engine. Below the threshold every group is mounted and drawn; above it `@tanstack/react-virtual` (D10) picks
// the range and this module turns the range into in-flow slices with
// spacers. The timeline anchors a measured message row in either mode.
// Heights are cached per (experience, width bucket, group key) and serve as
// the engine's estimates, so a switch into windowing starts from the heights
// the reader already saw.

/**
 * Above this many loaded messages the timeline windows its groups: one page (a Space channel reads
 * 50) is drawn whole, the second already windows. At 400 (before 2026-12-06) a Space channel, which
 * keeps eight pages of 50, never windowed, and 400 messages held ~10k nodes that every scroll
 * frame painted and re-layerized.
 */
export const WINDOW_THRESHOLD_MESSAGES = 100;
/** The windowing engine's estimate for a group never measured. */
export const ESTIMATED_GROUP_HEIGHT_PX = 96;
/** Groups mounted beyond each edge of the viewport while windowed. */
export const OVERSCAN_GROUPS = 12;
/** Widths inside one bucket share cached heights. */
export const WIDTH_BUCKET_PX = 48;
/** The cache forgets its oldest entries beyond this many. */
export const HEIGHT_CACHE_LIMIT = 6_000;
/** Programmatic smooth scrolling covers at most this many viewports (longer jumps teleport first). */
export const SMOOTH_JUMP_VIEWPORTS = 3;
/** A jump-to-message highlight lasts this long. */
export const HIGHLIGHT_MS = 2_000;
/** A new-message announcement is sent at most once per this interval; later ones are dropped. */
export const ANNOUNCE_INTERVAL_MS = 3_000;

export function shouldWindow(totalMessages: number): boolean {
  return totalMessages > WINDOW_THRESHOLD_MESSAGES;
}

export function widthBucket(width: number): number {
  return Math.max(0, Math.floor(width / WIDTH_BUCKET_PX));
}

/** The cache scope: heights depend on the experience's type and spacing and on the width. */
export function heightScope(experience: string, width: number): string {
  return `${experience}|${widthBucket(width)}`;
}

export class HeightCache {
  private readonly heights = new Map<string, number>();

  constructor(private readonly limit = HEIGHT_CACHE_LIMIT) {}

  get(scope: string, key: string): number | undefined {
    return this.heights.get(`${scope}|${key}`);
  }

  set(scope: string, key: string, height: number): void {
    const id = `${scope}|${key}`;
    this.heights.delete(id);
    this.heights.set(id, height);
    if (this.heights.size > this.limit) {
      const oldest = this.heights.keys().next();
      if (oldest.done !== true) this.heights.delete(oldest.value);
    }
  }

  estimate(scope: string, key: string): number {
    return this.get(scope, key) ?? ESTIMATED_GROUP_HEIGHT_PX;
  }

  get size(): number {
    return this.heights.size;
  }
}

// ---------------------------------------------------------------------------
// Slices: the mounted groups in order, with spacers standing in for the rest.

export interface ItemBox {
  start: number;
  end: number;
}

export type WindowSlice =
  | { kind: "item"; index: number }
  | { kind: "spacer"; key: string; height: number };

/**
 * Merges the engine's range with the indexes that must stay mounted (the
 * focused, edited and highlighted groups), sorted and unique.
 */
export function mountedIndexes(range: readonly number[], kept: readonly number[], count: number): number[] {
  const all = new Set<number>();
  for (const index of range) if (index >= 0 && index < count) all.add(index);
  for (const index of kept) if (index >= 0 && index < count) all.add(index);
  return [...all].sort((a, b) => a - b);
}

/**
 * Lays mounted indexes out in flow: a spacer before the first, between
 * non-adjacent ones and after the last, each as tall as the groups it
 * replaces. `origin` is the list's start offset in the scroller (the
 * engine's scroll margin); `total` its full height.
 */
export function windowSlices(
  indexes: readonly number[],
  box: (index: number) => ItemBox,
  origin: number,
  total: number,
): WindowSlice[] {
  const slices: WindowSlice[] = [];
  let cursor = origin;
  for (const index of indexes) {
    const { start, end } = box(index);
    const gap = start - cursor;
    if (gap > 0.5) slices.push({ kind: "spacer", key: `before-${index}`, height: gap });
    slices.push({ kind: "item", index });
    cursor = end;
  }
  const tail = origin + total - cursor;
  if (tail > 0.5) slices.push({ kind: "spacer", key: "end", height: tail });
  return slices;
}

/** Every group mounted: the unwindowed layout. */
export function allSlices(count: number): WindowSlice[] {
  return Array.from({ length: count }, (_, index) => ({ kind: "item", index }) as const);
}

// ---------------------------------------------------------------------------
// Older pages and jumps.

export type OlderStatus = "idle" | "loading" | "error";

/** Older pages load automatically within one viewport of the top; an error waits for Retry. */
export function shouldLoadOlder(input: {
  hasOlder: boolean;
  status: OlderStatus;
  scrollTop: number;
  clientHeight: number;
}): boolean {
  return input.hasOlder && input.status === "idle" && input.scrollTop <= input.clientHeight;
}

/**
 * The height a group's measurement records, or null to keep the one recorded before. A hidden
 * timeline (React Activity's `display: none` while another Space or page is shown) measures every
 * group at 0; recording that would collapse the engine's offsets and the height cache until the
 * next measurement, and the reader would come back to rows laid out from wrong heights.
 */
export function measuredHeight(size: number | undefined, viewportHeight: number): number | null {
  if (size === undefined || !Number.isFinite(size) || size <= 0 || viewportHeight <= 0) return null;
  return size;
}

/** A reader's wheel, touch, pointer or navigation key this recently counts as their own scrolling. */
export const READER_INTENT_MS = 1_500;

/**
 * Newer pages (below the last group of a window that stops short of the newest message) load
 * within one viewport of the bottom, and only while the reader is scrolling there themselves:
 * a trim or a jump that moves the view never pages down. An error waits for Retry.
 */
export function shouldLoadNewer(input: {
  hasNewer: boolean;
  status: OlderStatus;
  distanceFromBottom: number;
  clientHeight: number;
  sinceIntentMs: number;
}): boolean {
  return (
    input.hasNewer &&
    input.clientHeight > 0 &&
    input.status === "idle" &&
    input.distanceFromBottom <= input.clientHeight &&
    input.sinceIntentMs <= READER_INTENT_MS
  );
}

export interface JumpPlan {
  /** An instant scroll by this many px before the smooth part (0 for none). */
  teleportBy: number;
  /** The final scroll is smooth (false only under reduced motion). */
  smooth: boolean;
}

/**
 * Smooth scrolling only for jumps of three viewports or fewer; a longer one
 * teleports to one viewport short of the target and smooth-scrolls the last
 * viewport (design-system 6.46). Reduced motion never scrolls smoothly.
 */
export function jumpPlan(distance: number, clientHeight: number, reducedMotion: boolean): JumpPlan {
  if (reducedMotion) return { teleportBy: 0, smooth: false };
  if (Math.abs(distance) <= SMOOTH_JUMP_VIEWPORTS * clientHeight) return { teleportBy: 0, smooth: true };
  return { teleportBy: distance - Math.sign(distance) * clientHeight, smooth: true };
}

/** The scrollTop that centres an element, clamped to the scroll range. */
export function centredTop(input: {
  scrollTop: number;
  /** The element's top relative to the viewport's top edge. */
  elementTop: number;
  elementHeight: number;
  clientHeight: number;
  scrollHeight: number;
}): number {
  const centred =
    input.scrollTop + input.elementTop - Math.max(0, (input.clientHeight - input.elementHeight) / 2);
  return Math.min(Math.max(0, centred), Math.max(0, input.scrollHeight - input.clientHeight));
}

/**
 * Where each key sits in one `groups` array, built once per data change so lookups on render and
 * scroll never walk the groups: a group's own key or a message key inside it, the newest group
 * winning where a key repeats.
 */
export interface GroupIndex {
  /** The group whose key is `key` or which holds the message `key`, else -1. */
  of(key: string): number;
  /** The group whose own key is `key`, else -1. */
  ofGroup(key: string): number;
  readonly count: number;
}

export function groupIndex<G>(
  groups: readonly G[],
  groupKey: (group: G) => string,
  messageKeys?: (group: G) => readonly string[],
): GroupIndex {
  const byGroup = new Map<string, number>();
  const byKey = new Map<string, number>();
  groups.forEach((group, index) => {
    const key = groupKey(group);
    byGroup.set(key, index);
    byKey.set(key, index);
    if (messageKeys !== undefined) for (const message of messageKeys(group)) byKey.set(message, index);
  });
  return {
    of: (key) => byKey.get(key) ?? -1,
    ofGroup: (key) => byGroup.get(key) ?? -1,
    count: groups.length,
  };
}

// ---------------------------------------------------------------------------
// The reader's anchor: the first row whose bottom is below the viewport's top
// edge. It is recorded by message key, by group key and by the group's distance
// from the newest group, so a page boundary that regroups on prepend (a new
// first message re-keys the group) still resolves to the group that now holds
// the reader's row: through the owner's `messageKeys` when given, else by its
// position from the end, which an older page never changes.

/** Binary search over items in document order: the first whose bottom is below `edge`, or -1. */
export function firstIndexBelow(count: number, bottomOf: (index: number) => number, edge: number): number {
  if (count === 0) return -1;
  let low = 0;
  let high = count - 1;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (bottomOf(middle) > edge) high = middle;
    else low = middle + 1;
  }
  return bottomOf(low) > edge ? low : -1;
}

export interface ReaderAnchor {
  /** The row's message key. */
  row: string;
  /** The key of the group that held the row when it was recorded. */
  group: string;
  /** That group's distance from the newest group (0 for the newest). */
  fromEnd: number;
}

/** The index of the group holding the anchor row now, else of its old group, else -1. */
export function resolveAnchorIndex(index: GroupIndex, anchor: ReaderAnchor | null): number {
  if (anchor === null || index.count === 0) return -1;
  const byRow = index.of(anchor.row);
  if (byRow >= 0) return byRow;
  const byGroup = index.ofGroup(anchor.group);
  if (byGroup >= 0) return byGroup;
  return Math.max(0, index.count - 1 - anchor.fromEnd);
}

// ---------------------------------------------------------------------------
// Arrivals: a group plays its arrival once, when it lands in view. Groups that
// arrive while the reader is away (the append did not follow) and are not
// mounted are settled at once, so they never animate later when scrolled to.

/** The settled-set entries ("token:key") for arrived groups that should never animate. */
export function arrivalsToSettle(
  token: number,
  arrivedKeys: readonly string[],
  isMounted: (key: string) => boolean,
  followed: boolean,
): string[] {
  if (followed) return [];
  return arrivedKeys.filter((key) => !isMounted(key)).map((key) => `${token}:${key}`);
}

/** Drops settled entries of earlier arrivals; only the current token can still replay. */
export function pruneSettled(settled: ReadonlySet<string>, token: number): Set<string> {
  const prefix = `${token}:`;
  return new Set([...settled].filter((entry) => entry.startsWith(prefix)));
}

// ---------------------------------------------------------------------------
// Rate-limited announcements: the first new row from another person is spoken
// at once; rows that arrive inside the interval are dropped, never queued.
// No timer runs between announcements.

export interface Announcer {
  push(text: string): void;
}

export function createAnnouncer(
  emit: (text: string) => void,
  intervalMs = ANNOUNCE_INTERVAL_MS,
  now: () => number = () => performance.now(),
): Announcer {
  let last = Number.NEGATIVE_INFINITY;
  return {
    push(text) {
      const at = now();
      if (at - last < intervalMs) return;
      last = at;
      emit(text);
    },
  };
}
