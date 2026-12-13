// Timeline (design-system 6.46): the message list shared by Space channels
// and direct messages. The owner passes groups oldest first and renders each
// group; the timeline owns scrolling: stick-to-bottom, older pages with a
// skeleton band that reserves their space, scroll anchoring, the date and
// "New messages" dividers, the jump pill, windowing above 100 messages, the
// jump to a message with its 2 s highlight, arrival motion and throttled
// announcements, and a row the reader toggles (a collapsed run shown or
// hidden) held exactly where it is through the resize it causes. An owner
// whose window stops short of the newest message (`hasNewer`) gets newer
// pages below the last group as the reader scrolls down, and the jump pill
// takes the reader back to the newest messages.
//
// Groups stay in normal flow in both modes: windowed, spacers stand in for
// the unmounted groups. Unwindowed, the browser's scroll anchoring
// (`overflow-anchor`) holds the reader through size changes; windowed, the
// engine (`@tanstack/react-virtual`, D10) does, with the browser's anchoring
// off. In both, a snapshot taken before each data commit corrects whatever
// was left over (`AnchorKeeper`), and the engine's offset is kept equal to
// the DOM's after every correction and measurement. The policy lives in
// `stickToBottom.ts` and `timelineWindow.ts`.
//
// Why one component: stick-to-bottom, windowing, anchoring, arrivals and the
// highlight share one set of refs (the stick state, the reader's anchor, the
// mounted elements, the engine) and depend on one commit ordering (the
// snapshot before the data commit, its correction, then the engine's offset
// and the appends' follow). Splitting them into hooks would pass the same
// refs around without removing the coupling; the self-contained leaves live
// in `timeline/`.

import { measureElement as measureWithEngine, useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown } from "lucide-react";
import { createContext, useContext, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useDecor } from "../../theme/decorSlots";
import { useAppearance } from "../../theme/useAppearance";
import { announceMessage } from "../primitive/liveAnnouncer";
import { startPinSettle } from "./pinSettle";
import { readingPosition, rememberPosition, restoredTop } from "./timeline/readingPosition";
import {
  INITIAL_STICK,
  PIN_THRESHOLD_PX,
  bottomTop,
  distanceFromBottom,
  stickOnAppend,
  stickOnResize,
  stickOnScroll,
  stickRelease,
  stickToNewest,
  tailGrowth,
  tailMark,
  type ScrollMetrics,
  type StickState,
  type TailMark,
} from "./stickToBottom";
import {
  AnchorKeeper,
  findRow,
  firstVisibleRow,
  isNavigationKey,
  inView,
  lastFocusableOf,
  lastRowOf,
  metricsOf,
  scrollElementIntoView,
} from "./timeline/timelineDom";
import {
  ArrivalSlot,
  OlderBand,
  TimelineItem,
  arrivalName,
  lastOf,
  type TimelineGroupInfo,
} from "./timeline/TimelineParts";
import { localDayKey } from "./messageGrouping";
import {
  HIGHLIGHT_MS,
  HeightCache,
  OVERSCAN_GROUPS,
  READER_INTENT_MS,
  allSlices,
  arrivalsToSettle,
  createAnnouncer,
  groupIndex,
  heightScope,
  measuredHeight,
  mountedIndexes,
  pruneSettled,
  resolveAnchorIndex,
  shouldLoadNewer,
  shouldLoadOlder,
  shouldWindow,
  windowSlices,
  type Announcer,
  type OlderStatus,
  type ReaderAnchor,
  type WindowSlice,
} from "./timelineWindow";

export type { OlderStatus, TimelineGroupInfo };

/** Narrow multi-window surfaces opt into bounded rows and focused-only announcements. */
export const HubTimelinePolicyContext = createContext<{ windowing: "auto" | "always"; announce: boolean }>({ windowing: "auto", announce: true });

export interface HubTimelineProps<G> {
  /** Stable across history revisions, also the React key when switching conversations. */
  scrollScope?: string;
  /** Oldest first. */
  groups: readonly G[];
  groupKey(group: G): string;
  /** Pass a stable function (`useCallback`): windowed groups re-render only when it changes. */
  renderGroup(group: G, info: TimelineGroupInfo): ReactNode;
  /** The beginning of the conversation (`ChannelStart`), shown once no older page is left. */
  head?: ReactNode;
  hasOlder: boolean;
  olderStatus: OlderStatus;
  /** Loads the next older page (automatically near the top, or from Retry). */
  onLoadOlder(): void;
  /** The reader reached the newest message (mark as read). */
  onReachNewest?(): void;
  /** The jump pill: "N new messages", or the plain jump to the newest for 0. */
  jumpLabel(count: number): string;
  /** The group the "New messages" divider sits above. */
  newDividerKey?: string | null;
  /** The list's accessible name. */
  label: string;
  /** A message (or group) key to scroll to and highlight for 2 s. */
  highlightKey?: string | null;
  /** The highlight of `key` ended (only while `key` is still the current `highlightKey`): the owner clears it. */
  onHighlightEnd?(key: string): void;
  /** Messages in a group (default 1): windowing and the jump pill count messages. */
  messageCount?(group: G): number;
  /** The message keys in a group, for jumps and anchoring to a message inside a group. */
  messageKeys?(group: G): readonly string[];
  /** The group holds the reader's own messages: its arrival follows to the bottom. */
  isOwn?(group: G): boolean;
  /**
   * The group's calendar day; a date divider opens every new day. `detail`
   * is the date written out beside a relative label ("Today" and "Thu 25
   * Sep"), for the dialects that print both.
   */
  dayOf?(group: G): { key: string; label: string; detail?: string };
  /** The "New messages" divider's text; `read` fades it but keeps its space. */
  newDivider?: { label: string; read: boolean };
  /** The older-page band's copy. */
  olderCopy: { loading: string; failed: string; retry: string };
  /** The polite announcement for one new group from another person ("Aiko: hello"), or undefined. */
  announce?(group: G): string | undefined;
  /** Group keys that must stay mounted while windowed (the message being edited). */
  keepMounted?: readonly string[];
  /**
   * Newer messages exist below the last group (the owner's window stops short of the newest
   * message): the timeline never follows the bottom, a band below the last group loads the
   * next newer page as the reader scrolls there, and the jump pill shows the newest again.
   */
  hasNewer?: boolean;
  newerStatus?: OlderStatus;
  /** Loads the next newer page (near the bottom while the reader scrolls there, or from Retry). */
  onLoadNewer?(): void;
  /** The newer band's copy. */
  newerCopy?: { loading: string; failed: string; retry: string };
  /** The jump pill while `hasNewer`: the owner shows the newest again; the timeline follows it. */
  onJumpToNewest?(): void;
  /** The reader's top row (a message key) after they scrolled, or null while following the newest. */
  onReaderRow?(key: string | null): void;
  /** Each change scrolls to the newest message and follows it (a send while older ones were shown). */
  followToken?: number;
}

/** Heights survive remounts (a channel left and opened again starts from its real heights). */
const heightCache = new HeightCache();

const one = () => 1;
const never = () => false;
const NO_GROWTH = { fromOthers: 0, own: false };
/** A reader's scroll counts as resting once no scroll event came for this long. */
const SCROLL_REST_MS = 150;
/** The light follow after an own send (#59): short, eased out; instant under reduced motion or for a long way. */
const OWN_SEND_SCROLL_MS = 200;

interface Arrival {
  token: number;
  /** New groups appended at the end. */
  keys: ReadonlySet<string>;
  /** A group that gained rows at its end. */
  tailKey: string | null;
}

interface Highlight {
  key: string;
  groupKey: string;
}

export function HubTimeline<G>(props: HubTimelineProps<G>) {
  const {
    groups,
    groupKey,
    renderGroup,
    head,
    hasOlder,
    olderStatus,
    onLoadOlder,
    onReachNewest,
    jumpLabel,
    newDividerKey = null,
    label,
    highlightKey = null,
    onHighlightEnd,
    messageCount = one,
    messageKeys,
    isOwn = never,
    dayOf,
    newDivider,
    olderCopy,
    announce: requestedAnnounce,
    keepMounted,
    hasNewer = false,
    newerStatus = "idle",
    onLoadNewer,
    newerCopy,
    onJumpToNewest,
    onReaderRow,
    followToken = 0,
  } = props;
  const policy = useContext(HubTimelinePolicyContext);
  const announce = policy.announce ? requestedAnnounce : undefined;
  const { effective, reduced } = useAppearance();
  const ArrivalEffect = useDecor("ArrivalEffect");

  const viewportRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLOListElement>(null);
  const { scrollScope } = props;
  const [saved] = useState(() => readingPosition(scrollScope));
  const stick = useRef<StickState>(saved?.stick ?? INITIAL_STICK);
  const lastTop = useRef(stick.current.lastTop);
  const restoring = useRef(true);
  /** The reader's top row, recorded on every scroll in both modes. */
  const anchor = useRef<ReaderAnchor | null>(saved?.anchor ?? null);
  const anchorDirty = useRef(true);
  const anchorOffset = useRef<number | null>(saved?.offset ?? null);
  const geometryScope = useRef<{ width: number; look: string } | null>(null);
  const geometryTarget = useRef<{ row: string; offset: number; frames: number; quiet: number } | null>(null);
  const geometryFrame = useRef<number | null>(null);
  const currentLook = useRef(effective.look);
  currentLook.current = effective.look;
  const elements = useRef(new Map<string, HTMLLIElement>());
  const [pill, setPill] = useState({ visible: false, count: 0 });
  const pillState = useRef(pill);
  const [viewportWidth, setViewportWidth] = useState(0);
  const [listOrigin, setListOrigin] = useState(0);
  const [highlight, setHighlight] = useState<Highlight | null>(null);
  const [focusedKey, setFocusedKey] = useState<string | null>(null);
  const [, rerender] = useState(0);
  /** A keyboard jump to the newest message focuses its last row once that group is mounted. */
  const pendingFocus = useRef(false);
  /** A row the reader toggled, and its offset from the viewport's top then (`holdPosition`). */
  const held = useRef<{ element: HTMLElement; offset: number } | null>(null);
  /**
   * Blank space under the list that a held row needed (a run hidden at the very bottom would
   * otherwise pull the row down as the scroll position clamps). The reader's scrolling up
   * consumes it out of view, and an arrival drops it.
   */
  const slackRef = useRef<HTMLDivElement>(null);
  const slack = useRef(0);
  const setSlack = useCallback((px: number) => {
    slack.current = px;
    if (slackRef.current !== null) slackRef.current.style.blockSize = px > 0 ? `${px}px` : "";
  }, []);

  const groupCount = useRef(groups.length);
  groupCount.current = groups.length;
  const total = useMemo(() => groups.reduce((sum, group) => sum + messageCount(group), 0), [groups, messageCount]);
  const windowed = policy.windowing === "always" || shouldWindow(total);
  // Each group's day once per data change, not once per scroll render; `today` moves the
  // "Today" and "Yesterday" labels on at midnight.
  const today = localDayKey(Date.now());
  const days = useMemo(() => (dayOf === undefined ? null : groups.map((group) => dayOf(group))),
    [dayOf, groups, today]);

  // Heights are cached per experience and width bucket (6.46). Estimates read the rendered
  // scope; measurements are written under the live one, read when they are taken.
  const experienceRef = useRef(effective.experience);
  experienceRef.current = effective.experience;
  const estimateScope = heightScope(effective.experience, viewportWidth);
  const estimateScopeRef = useRef(estimateScope);
  estimateScopeRef.current = estimateScope;
  const liveScope = useCallback(
    () => heightScope(experienceRef.current, viewportRef.current?.clientWidth ?? 0),
    [],
  );

  // -------------------------------------------------------------------------
  // Tail growth and arrivals, computed from the committed previous tail.

  const tailAccessors = useMemo(
    () => ({ keyOf: groupKey, countOf: messageCount, isOwn }),
    [groupKey, messageCount, isOwn],
  );
  const committedTail = useRef<TailMark | null>(saved?.tail ?? null);
  const committedArrival = useRef<Arrival | null>(null);
  /** The committed groups stopped short of the newest: what lands below them is a page, not an arrival. */
  const committedNewer = useRef(saved?.hasNewer ?? hasNewer);
  const remember = useCallback(() => {
    if (scrollScope === undefined || restoring.current) return;
    rememberPosition(scrollScope, {
      stick: { ...stick.current, lastTop: lastTop.current }, anchor: anchor.current,
      offset: anchorOffset.current, tail: committedTail.current, hasNewer: committedNewer.current,
    });
  }, [scrollScope]);
  const growth = useMemo(
    () => (committedNewer.current ? NO_GROWTH : tailGrowth(committedTail.current, groups, tailAccessors)),
    // The previous tail is read once per new `groups`.
    [groups, tailAccessors],
  );
  const arrival = useMemo<Arrival | null>(() => {
    const previous = committedArrival.current;
    if (growth.fromOthers === 0 && !growth.own) return previous;
    const tail = committedTail.current;
    const keys = new Set<string>();
    let tailKey: string | null = null;
    for (let index = groups.length - 1; index >= 0; index -= 1) {
      const key = groupKey(groups[index]);
      if (tail !== null && key === tail.key) {
        if (messageCount(groups[index]) > tail.count) tailKey = key;
        break;
      }
      keys.add(key);
    }
    return { token: (previous?.token ?? 0) + 1, keys, tailKey };
  }, [growth, groups, groupKey, messageCount]);
  /**
   * The newest group that gained rows from another person in this commit: the one row the
   * polite live region announces. History pages and the reader's own sends never match.
   */
  const announcedGroup = useMemo<G | null>(() => {
    if (committedNewer.current || growth.fromOthers === 0) return null;
    const tail = committedTail.current;
    for (let index = groups.length - 1; index >= 0; index -= 1) {
      const group = groups[index];
      if (tail !== null && groupKey(group) === tail.key) {
        return !isOwn(group) && messageCount(group) > tail.count ? group : null;
      }
      if (!isOwn(group)) return group;
    }
    return null;
  }, [growth, groups, groupKey, isOwn, messageCount]);
  // Arrivals that must not animate again ("token:key"): ended, or landed out of view.
  const settledArrivals = useRef(new Set<string>());
  const settleArrival = useCallback((key: string, token: number) => {
    settledArrivals.current.add(`${token}:${key}`);
  }, []);

  // -------------------------------------------------------------------------
  // Windowing engine. Its offset always equals the DOM's: after each measurement
  // (pinned writes the bottom first) and after each anchoring correction.

  const itemKey = useCallback((index: number) => groupKey(groups[index]), [groups, groupKey]);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: groups.length,
    enabled: windowed,
    getScrollElement: () => viewportRef.current,
    getItemKey: itemKey,
    estimateSize: (index) => heightCache.estimate(estimateScopeRef.current, itemKey(index)),
    measureElement: (element, entry, instance) => {
      const key = element.dataset.key;
      // Hidden (another Space or page shown), every group measures 0: the last real height stays.
      const size = measuredHeight(measureWithEngine(element, entry, instance), viewportRef.current?.clientHeight ?? 0);
      if (size === null) {
        const index = Number(element.dataset.index);
        return instance.measurementsCache[index]?.size ?? heightCache.estimate(estimateScopeRef.current, key ?? "");
      }
      if (key !== undefined) heightCache.set(liveScope(), key, size);
      // Pinned, the newest message stays in view and the engine's offset follows the DOM's
      // (the DOM already holds any earlier adjustment, so none is carried over). Unpinned,
      // the engine applies its own adjustment for a group above the viewport.
      const viewport = viewportRef.current;
      if (viewport !== null && viewport.clientHeight > 0 && viewport.scrollHeight > 0 && stick.current.pinned) {
        viewport.scrollTop = bottomTop(metricsOf(viewport));
        lastTop.current = viewport.scrollTop;
        instance.scrollOffset = viewport.scrollTop;
        instance.scrollAdjustments = 0;
      }
      return size;
    },
    overscan: OVERSCAN_GROUPS,
    scrollMargin: listOrigin,
    // A pinned first range starts at the end; an unpinned one where the reader is.
    initialOffset: () => (stick.current.pinned ? Number.MAX_SAFE_INTEGER : lastTop.current),
  });
  // Windowed, the engine holds the reader when a group above the reader's anchor row changes
  // size (the browser's own anchoring is off there, so the two never both correct). Without
  // an anchor: a group measured for the first time above the top edge, or a measured one
  // wholly above it. Pinned, the measurement already wrote the bottom. Data commits are
  // corrected by the snapshot.
  const anchorIndex = useRef(-1);
  /** The engine's range the last render mounted (windowed). */
  const renderedRange = useRef<{ startIndex: number; endIndex: number } | null>(null);
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (item, _delta, instance) => {
    if (stick.current.pinned) return false;
    if (anchorIndex.current >= 0) return item.index < anchorIndex.current;
    const offset = instance.scrollOffset ?? 0;
    return instance.itemSizeCache.has(item.key) ? item.end <= offset : item.start < offset;
  };

  // Every key's group, once per data change: renders and scrolls look keys up without walking.
  const keyIndex = useMemo(() => groupIndex(groups, groupKey, messageKeys), [groups, groupKey, messageKeys]);
  const highlightIndex = useMemo(
    () => (highlight === null ? -1 : keyIndex.ofGroup(highlight.groupKey)),
    [keyIndex, highlight],
  );
  const keptIndexes = useMemo(() => {
    const kept: number[] = [];
    if (highlightIndex >= 0) kept.push(highlightIndex);
    const keys = focusedKey === null ? (keepMounted ?? []) : [focusedKey, ...(keepMounted ?? [])];
    for (const key of keys) {
      const index = keyIndex.ofGroup(key);
      if (index >= 0) kept.push(index);
    }
    return kept;
  }, [keyIndex, highlightIndex, keepMounted, focusedKey]);

  // The group holding the reader's top row: kept mounted while windowed.
  anchorIndex.current = resolveAnchorIndex(keyIndex, anchor.current);
  let slices: WindowSlice[];
  if (windowed) {
    const range = virtualizer.getVirtualItems().map((item) => item.index);
    const engineRange = virtualizer.calculateRange();
    renderedRange.current = engineRange === null ? null : { startIndex: engineRange.startIndex, endIndex: engineRange.endIndex };
    // The reader's group stays mounted through a data commit, whatever the range, so the
    // snapshot finds its row after an older page lands (also on the commit that turns
    // windowing on); a pending focus keeps the newest group mounted.
    const kept = [...keptIndexes, anchorIndex.current];
    if (pendingFocus.current) kept.push(groups.length - 1);
    const indexes = mountedIndexes(range, kept, groups.length);
    const boxes = virtualizer.measurementsCache;
    slices = windowSlices(
      indexes,
      (index) => boxes[index] ?? { start: listOrigin, end: listOrigin },
      listOrigin,
      virtualizer.getTotalSize(),
    );
  } else {
    slices = allSlices(groups.length);
  }

  // -------------------------------------------------------------------------
  // Scroll, resize and pinning.

  const syncPill = useCallback((state: StickState, metrics: ScrollMetrics | null) => {
    const far = metrics !== null && distanceFromBottom(metrics) > 2 * metrics.clientHeight;
    const visible = !state.pinned && (state.unseen > 0 || far);
    const current = pillState.current;
    if (current.visible === visible && current.count === state.unseen) return;
    pillState.current = { visible, count: state.unseen };
    setPill(pillState.current);
  }, []);

  const reachNewest = useRef(onReachNewest);
  reachNewest.current = onReachNewest;
  const loadOlder = useRef(onLoadOlder);
  loadOlder.current = onLoadOlder;
  const older = useRef({ hasOlder, olderStatus });
  older.current = { hasOlder, olderStatus };
  // Newer pages: the reader's own scrolling only (the last wheel, touch, pointer or key).
  const newer = useRef({ hasNewer, newerStatus });
  newer.current = { hasNewer, newerStatus };
  const loadNewer = useRef(onLoadNewer);
  loadNewer.current = onLoadNewer;
  const intentAt = useRef(Number.NEGATIVE_INFINITY);
  /** A jump to a message's scrolling and re-centring frames, cancelled by the reader's own input. */
  const cancelJump = useRef<(() => void) | null>(null);
  const stopJump = useCallback(() => {
    cancelJump.current?.();
    cancelJump.current = null;
  }, []);
  /** The reader's last wheel, touch or navigation key (never a pointer press). */
  const gestureAt = useRef(Number.NEGATIVE_INFINITY);
  /**
   * While the reader wheels or swipes, the root carries `data-scrolling` and the rows stop
   * hit-testing (`pointer-events: none`): a row sliding under a still cursor no longer changes
   * its hover state every frame, which repainted and re-layerized the whole list on each frame
   * (2026-12-06 measurement). The hover comes back once the scroll rests.
   */
  const rootRef = useRef<HTMLDivElement>(null);
  const scrollingTimer = useRef<number | null>(null);
  const endScrolling = useCallback(() => {
    if (scrollingTimer.current !== null) window.clearTimeout(scrollingTimer.current);
    scrollingTimer.current = null;
    rootRef.current?.removeAttribute("data-scrolling");
  }, []);
  const markScrolling = useCallback(() => {
    const root = rootRef.current;
    if (root === null) return;
    if (scrollingTimer.current === null) root.setAttribute("data-scrolling", "");
    else window.clearTimeout(scrollingTimer.current);
    scrollingTimer.current = window.setTimeout(endScrolling, SCROLL_REST_MS);
  }, [endScrolling]);
  const newerRequested = useRef(false);
  /** The pill (or a send) asked for the newest while newer pages were missing: follow it once it lands. */
  const awaitingNewest = useRef(false);
  const requestNewer = useCallback((metrics: ScrollMetrics) => {
    const { hasNewer: more, newerStatus: status } = newer.current;
    // The newest messages are on their way back: no page in between.
    if (newerRequested.current || loadNewer.current === undefined || awaitingNewest.current) return;
    const input = {
      hasNewer: more,
      status,
      distanceFromBottom: distanceFromBottom(metrics),
      clientHeight: metrics.clientHeight,
      sinceIntentMs: performance.now() - intentAt.current,
    };
    if (!shouldLoadNewer(input)) return;
    newerRequested.current = true;
    loadNewer.current();
  }, []);
  const readerReport = useRef(onReaderRow);
  readerReport.current = onReaderRow;
  const reportedRow = useRef<string | null | undefined>(undefined);
  /** Tells the owner the reader's top row when it changed (null while following the newest). */
  const reportReader = useCallback(() => {
    const row = stick.current.pinned ? null : (anchor.current?.row ?? null);
    if (row === reportedRow.current) return;
    reportedRow.current = row;
    readerReport.current?.(row);
  }, []);

  // One request per page: cleared when the groups or the status change.
  const olderRequested = useRef(false);
  const requestOlder = useCallback((metrics: ScrollMetrics) => {
    const { hasOlder: more, olderStatus: status } = older.current;
    if (awaitingNewest.current || olderRequested.current || (restoring.current && lastTop.current > 0)) return;
    const { scrollTop, clientHeight } = metrics;
    const input = { hasOlder: more, status, scrollTop, clientHeight };
    if (!shouldLoadOlder(input)) return;
    olderRequested.current = true;
    loadOlder.current();
  }, []);

  /**
   * Keeps the engine's offset equal to the DOM's; re-renders only when that moves the range of
   * mounted groups. A scroll inside the range (most wheel steps) renders nothing.
   */
  const syncEngine = useCallback(
    (scrollTop: number) => {
      lastTop.current = scrollTop;
      if (!virtualizer.options.enabled) return;
      // The DOM's offset already includes the engine's pending adjustments.
      virtualizer.scrollAdjustments = 0;
      if (virtualizer.scrollOffset === scrollTop) return;
      virtualizer.scrollOffset = scrollTop;
      const range = virtualizer.calculateRange();
      const shown = renderedRange.current;
      if (range !== null && shown !== null && range.startIndex === shown.startIndex && range.endIndex === shown.endIndex) {
        return;
      }
      rerender((count) => count + 1);
    },
    [virtualizer],
  );

  const scrollToBottom = useCallback(() => {
    const viewport = viewportRef.current;
    if (viewport === null || !groupCount.current || !viewport.clientHeight || !viewport.scrollHeight) return;
    viewport.scrollTop = bottomTop(metricsOf(viewport));
    syncEngine(viewport.scrollTop);
  }, [syncEngine]);

  /**
   * Follows the newest messages after the owner replaced the groups (the newest shown again):
   * the bottom of shorter content can lie above the old position, and that write must not read
   * as the reader scrolling up when its scroll event arrives.
   */
  const followNewest = useCallback(() => {
    const viewport = viewportRef.current;
    scrollToBottom();
    if (viewport !== null) stick.current = { ...stick.current, lastTop: viewport.scrollTop };
  }, [scrollToBottom]);

  /**
   * Follows a jump or own send to the true end (#59). Every frame re-reads the bottom, so a row measured,
   * an image decoded or the composer shrinking after the send is included; the follow settles after
   * two quiet frames (bounded at 60) and stops the moment the reader scrolls away. While it runs, it
   * owns the pinned writes the resize observer would make.
   */
  const followFrame = useRef<number | null>(null);
  const stopFollow = useCallback(() => {
    if (followFrame.current !== null) cancelAnimationFrame(followFrame.current);
    followFrame.current = null;
  }, []);
  const followToEnd = useCallback(() => {
    const viewport = viewportRef.current;
    if (viewport === null) return;
    stopFollow();
    const from = viewport.scrollTop;
    const distance = bottomTop(metricsOf(viewport)) - from;
    const animate = !reduced.motion && distance > 0 && distance <= 2 * viewport.clientHeight;
    if (!animate) scrollToBottom();
    const start = performance.now();
    let frames = 0;
    let quiet = 0;
    const step = (now: number) => {
      if (!viewport.clientHeight || !viewport.scrollHeight || !groupCount.current) {
        followFrame.current = null;
        return;
      }
      const target = bottomTop(metricsOf(viewport));
      const t = animate ? Math.min(1, (now - start) / OWN_SEND_SCROLL_MS) : 1;
      const top = t < 1 ? from + (target - from) * (1 - (1 - t) ** 3) : target;
      if (Math.abs(viewport.scrollTop - top) >= 0.5) {
        viewport.scrollTop = top;
        syncEngine(viewport.scrollTop);
      }
      stick.current = { ...stick.current, lastTop: viewport.scrollTop };
      frames += 1;
      if (t >= 1) quiet = Math.abs(target - viewport.scrollTop) < 0.5 ? quiet + 1 : 0;
      if (!stick.current.pinned || (t >= 1 && (quiet >= 2 || frames >= 60))) {
        followFrame.current = null;
        return;
      }
      followFrame.current = requestAnimationFrame(step);
    };
    followFrame.current = requestAnimationFrame(step);
  }, [reduced.motion, scrollToBottom, stopFollow, syncEngine]);

  /** The open-time settle loop (`pinSettle.ts`): while it runs, the timeline's own scroll writes never read as the reader. */
  const settleStop = useRef<(() => void) | null>(null);
  const stopSettle = useCallback(() => {
    settleStop.current?.();
    settleStop.current = null;
  }, []);

  const stopGeometryRestore = useCallback(() => {
    if (geometryTarget.current === null && geometryFrame.current === null) return;
    if (geometryFrame.current !== null) cancelAnimationFrame(geometryFrame.current);
    geometryFrame.current = null;
    geometryTarget.current = null;
    anchorDirty.current = true;
  }, []);
  const restoreGeometry = useCallback(function restoreGeometry(): void {
    geometryFrame.current = null;
    const target = geometryTarget.current;
    const viewport = viewportRef.current;
    const row = target === null ? null : findRow(listRef.current, target.row);
    if (target === null || viewport === null || row === null || viewport.clientHeight === 0 || stick.current.pinned) {
      stopGeometryRestore();
      return;
    }
    const drift = row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - target.offset;
    target.frames += 1;
    target.quiet = Math.abs(drift) < 0.5 ? target.quiet + 1 : 0;
    if (Math.abs(drift) >= 0.5) {
      viewport.scrollTop += drift;
      syncEngine(viewport.scrollTop);
    }
    // One owned frame; settle after two quiet frames, with a hard twelve-frame bound.
    if (target.quiet >= 2 || target.frames >= 12) stopGeometryRestore();
    else geometryFrame.current = requestAnimationFrame(restoreGeometry);
  }, [stopGeometryRestore, syncEngine]);
  const beginGeometryRestore = useCallback(() => {
    if (cancelJump.current || !virtualizer.options.enabled || stick.current.pinned || anchor.current === null || anchorOffset.current === null) return;
    geometryTarget.current ??= { row: anchor.current.row, offset: anchorOffset.current, frames: 0, quiet: 0 };
    if (geometryFrame.current === null) geometryFrame.current = requestAnimationFrame(restoreGeometry);
  }, [restoreGeometry, virtualizer]);
  const observeGeometryScope = useCallback((width: number) => {
    const previous = geometryScope.current;
    const next = { width, look: currentLook.current };
    if (previous !== null && (previous.width !== width || previous.look !== next.look)) beginGeometryRestore();
    geometryScope.current = next;
  }, [beginGeometryRestore]);

  /**
   * Records the reader's top row from the mounted rows, when one is really in view. After a
   * commit (`fresh` false) an anchor row still in view is kept, so the rows that land above it
   * and are measured later never move it; a scroll by the reader always records afresh.
   */
  const recordAnchor = useCallback((fresh: boolean) => {
    if (restoring.current) return;
    // Pinned readers follow the tail; no row anchor is needed until they scroll away.
    if (stick.current.pinned) {
      anchor.current = null;
      anchorOffset.current = null;
      anchorDirty.current = false;
      return;
    }
    // Geometry-owned scroll events must not replace the reader's original row mid-settle.
    // Real wheel, pointer and keyboard input cancels this ownership before its scroll.
    if (geometryTarget.current !== null) return;
    const viewport = viewportRef.current;
    const list = listRef.current;
    if (viewport === null || list === null) return;
    const knownRow = anchor.current === null ? null : findRow(list, anchor.current.row);
    // Range-only commits keep this row mounted. Reading its bounds again would force
    // style/layout just after the spacers changed, duplicating the scroll event's read.
    if (!fresh && !anchorDirty.current && knownRow !== null) return;
    anchorDirty.current = true;
    if (viewport.clientHeight === 0) return;
    if (!fresh && anchor.current !== null) {
      if (knownRow !== null && inView(knownRow, viewport)) {
        anchorOffset.current = knownRow.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
        anchorDirty.current = false;
        return;
      }
    }
    const found = firstVisibleRow(viewport, list);
    if (found === null || found.offset >= viewport.clientHeight) return;
    const { row, group, index } = found.anchor;
    anchor.current = { row, group, fromEnd: groupCount.current - 1 - index };
    anchorOffset.current = found.offset;
    anchorDirty.current = false;
  }, []);

  const restore = useCallback((viewport: HTMLDivElement) => {
    const metrics = metricsOf(viewport);
    // The browser can clamp the offset while replacing spacers, including a window
    // that momentarily fits the viewport. Honor a deliberate scroll to the start.
    const clamped = cancelJump.current === null && metrics.scrollTop === 0 && lastTop.current > 0 &&
      performance.now() - intentAt.current > READER_INTENT_MS;
    if (!groupCount.current || !metrics.clientHeight || !metrics.scrollHeight || clamped) restoring.current = true;
    if (!restoring.current) return true;
    const row = anchor.current && findRow(listRef.current, anchor.current.row);
    const drift = row && anchorOffset.current !== null
      ? row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - anchorOffset.current : null;
    const top = restoredTop(metrics, groupCount.current, { ...stick.current, lastTop: lastTop.current }, drift);
    if (top === null) return false;
    restoring.current = false;
    viewport.scrollTop = top;
    syncEngine(viewport.scrollTop);
    stick.current = { ...stick.current, lastTop: viewport.scrollTop };
    syncPill(stick.current, metricsOf(viewport));
    return true;
  }, [syncEngine, syncPill]);

  const handleScroll = useCallback(() => {
    const viewport = viewportRef.current;
    const list = listRef.current;
    // A hidden timeline (Activity, display none) reports 0 and must not lose its place.
    if (viewport === null || list === null || !restore(viewport)) return;
    // Slack the reader scrolled away from is out of view: it goes without moving anything.
    if (slack.current > 0) {
      const below = distanceFromBottom(metricsOf(viewport));
      if (below > 0) setSlack(Math.max(0, slack.current - below));
    }
    let metrics = metricsOf(viewport);
    const wasPinned = stick.current.pinned;
    const now = performance.now();
    const byReader = settleStop.current === null && now - intentAt.current <= READER_INTENT_MS;
    if (now - gestureAt.current <= READER_INTENT_MS) markScrolling();
    stick.current = stickOnScroll(stick.current, metrics, byReader);
    // Content shrank under a pinned reader (a group back at its placeholder height): back to the
    // newest, before anything decides from a scroll position nobody chose.
    if (stick.current.pinned && !byReader && distanceFromBottom(metrics) > PIN_THRESHOLD_PX) {
      scrollToBottom();
      metrics = metricsOf(viewport);
      stick.current = { ...stick.current, lastTop: metrics.scrollTop };
    }
    // Short of the newest message the bottom is not the newest: nothing to follow there.
    if (newer.current.hasNewer && !awaitingNewest.current) stick.current = stickRelease(stick.current);
    if (!stick.current.pinned) awaitingNewest.current = false;
    lastTop.current = metrics.scrollTop;
    recordAnchor(true);
    remember();
    syncPill(stick.current, metrics);
    reportReader();
    if (!wasPinned && stick.current.pinned) reachNewest.current?.();
    requestOlder(metrics);
    requestNewer(metrics);
  }, [syncPill, requestOlder, requestNewer, recordAnchor, reportReader, scrollToBottom, setSlack, markScrolling, restore, remember]);

  /**
   * Keeps the held row at its offset after a resize (inside the ResizeObserver callback, before
   * paint): the scroll position follows the row, with slack under the list where the end would
   * clamp it.
   */
  const applyHold = useCallback(
    (viewport: HTMLDivElement) => {
      const hold = held.current;
      if (hold === null || !hold.element.isConnected) return;
      const drift = hold.element.getBoundingClientRect().top - viewport.getBoundingClientRect().top - hold.offset;
      if (Math.abs(drift) < 0.5) return;
      const target = Math.max(0, viewport.scrollTop + drift);
      const room = target - bottomTop(metricsOf(viewport));
      if (room > 0) setSlack(slack.current + room);
      viewport.scrollTop = target;
      syncEngine(viewport.scrollTop);
    },
    [setSlack, syncEngine],
  );

  /**
   * A reader's action is about to resize a group (Show or Hide on a collapsed run): the timeline
   * stops following the newest message, and `element` keeps its place on screen through the
   * resize, including the engine's measurements over the next two frames.
   */
  const holdPosition = useCallback(
    (element: HTMLElement) => {
      const viewport = viewportRef.current;
      if (viewport === null) return;
      stick.current = stickRelease(stick.current);
      held.current = {
        element,
        offset: element.getBoundingClientRect().top - viewport.getBoundingClientRect().top,
      };
      window.requestAnimationFrame(() =>
        window.requestAnimationFrame(() => {
          if (held.current?.element === element) held.current = null;
        }),
      );
      syncPill(stick.current, metricsOf(viewport));
    },
    [syncPill],
  );

  // Data/geometry changes invalidate the anchor. A range-only commit needs a read only
  // when the scroll event could not find its new row among the previously mounted rows.
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    if (viewport !== null) observeGeometryScope(viewport.clientWidth);
  }, [effective.look, viewportWidth, observeGeometryScope]);
  useLayoutEffect(() => {
    anchorDirty.current = true;
  }, [effective, groups, head, hasOlder, olderStatus, viewportWidth, listOrigin, windowed]);
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    if (viewport && restore(viewport)) recordAnchor(false);
  });

  // Mount, and every reveal after React Activity hid the timeline: the stick state
  // (kept in refs) decides; an unpinned reader gets their place back and nothing is read.
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    const content = contentRef.current;
    const list = listRef.current;
    if (viewport === null || content === null || list === null) return undefined;
    setViewportWidth(viewport.clientWidth);
    setListOrigin(list.offsetTop);
    const observer = new ResizeObserver(() => {
      if (!restore(viewport)) return;
      const width = viewport.clientWidth;
      observeGeometryScope(width);
      // An own send's follow owns the pinned writes while it runs (it re-reads the bottom each frame).
      const target = followFrame.current === null ? stickOnResize(stick.current, metricsOf(viewport)) : null;
      if (target !== null) viewport.scrollTop = target;
      applyHold(viewport);
      syncEngine(viewport.scrollTop);
      anchorDirty.current = true;
      recordAnchor(false);
      remember();
      setViewportWidth(width);
      setListOrigin(list.offsetTop);
      // A group that grew or shrank changes the content's height: the older-page decision runs again.
      requestOlder(metricsOf(viewport));
    });
    observer.observe(viewport);
    observer.observe(content);
    const timeline = viewport.closest<HTMLElement>('[data-scope="timeline"][data-part="root"]');
    const intent = (event: Event) => {
      intentAt.current = performance.now();
      // A wheel, a touch or a key scrolls without a held pointer: the rows may stop hit-testing
      // while it runs. A pointer (a selection drag, the scrollbar) keeps them.
      gestureAt.current = event.type === "pointerdown" ? Number.NEGATIVE_INFINITY : intentAt.current;
      // The reader's own scrolling ends a jump's re-centring.
      stopJump();
      stopGeometryRestore();
      stopFollow();
      stopSettle();
    };
    for (const kind of ["wheel", "pointerdown", "touchstart", "keydown"]) {
      timeline?.addEventListener(kind, intent, { capture: true, passive: true });
    }
    // A navigation key scrolls the last scroller clicked even while the focus is elsewhere.
    const navigation = (event: KeyboardEvent) => {
      if (!isNavigationKey(event)) return;
      intentAt.current = performance.now();
      gestureAt.current = intentAt.current;
      stopSettle();
    };
    window.addEventListener("keydown", navigation, { capture: true, passive: true });
    // Groups that arrived or grew while the timeline was hidden are measured again now that it
    // shows: the engine's offsets come from the rows as they are drawn, not as they were.
    if (virtualizer.options.enabled) {
      for (const element of elements.current.values()) virtualizer.measureElement(element);
    }
    // A key that opened this timeline (arrows in a channel list) is not the reader scrolling it.
    intentAt.current = Number.NEGATIVE_INFINITY;
    stopSettle();
    if (stick.current.pinned && !newer.current.hasNewer && !restoring.current) {
      scrollToBottom();
      reachNewest.current?.();
      // Keep the newest message in view while rows, images and the composer settle after the open.
      settleStop.current = startPinSettle(
        {
          bottom: () => bottomTop(metricsOf(viewport)),
          scrollTop: () => viewport.scrollTop,
          write: (top) => {
            viewport.scrollTop = top;
            syncEngine(viewport.scrollTop);
            stick.current = { ...stick.current, lastTop: viewport.scrollTop };
          },
          pinned: () => stick.current.pinned,
          visible: () => viewport.clientHeight > 0 && viewport.scrollHeight > 0 && groupCount.current > 0,
          schedule: (step) => requestAnimationFrame(step),
          cancel: (handle) => cancelAnimationFrame(handle),
        },
        () => {
          settleStop.current = null;
        },
      );
    }
    reportReader();
    return () => {
      restoring.current = true;
      anchorDirty.current = true;
      stopGeometryRestore();
      stopFollow();
      stopSettle();
      for (const kind of ["wheel", "pointerdown", "touchstart", "keydown"]) {
        timeline?.removeEventListener(kind, intent, true);
      }
      window.removeEventListener("keydown", navigation, true);
      observer.disconnect();
      endScrolling();
    };
  }, [
    applyHold,
    restore,
    remember,
    virtualizer,
    scrollToBottom,
    syncEngine,
    recordAnchor,
    observeGeometryScope,
    stopGeometryRestore,
    stopFollow,
    stopSettle,
    reportReader,
    requestOlder,
    endScrolling,
    stopJump,
  ]);

  // Windowing turned on: hand the mounted groups to the engine.
  useLayoutEffect(() => {
    if (!windowed) return;
    for (const element of elements.current.values()) virtualizer.measureElement(element);
    if (stick.current.pinned) scrollToBottom();
  }, [windowed, virtualizer, scrollToBottom]);

  // Scope changes remeasure the mounted groups through ResizeObserver. Keep the engine's
  // offscreen sizes as estimates: clearing them resets hundreds of offsets while the
  // reader's scrollTop still belongs to the old geometry, losing their anchored row.

  // Appends: follow, count, announce, and remember the tail. Applied once per `groups`
  // (an Activity reveal re-runs the effect with the same data and must not re-apply it).
  const announcer = useRef<Announcer | null>(null);
  const announceRef = useRef(announce);
  announceRef.current = announce;
  useEffect(() => {
    announcer.current = createAnnouncer((text) => announceMessage(text));
    return () => {
      announcer.current = null;
    };
  }, []);

  const appliedGroups = useRef<readonly G[] | null>(null);
  useLayoutEffect(() => {
    const hadNewer = committedNewer.current;
    if (groups.length === 0) return;
    committedTail.current = tailMark(groups, tailAccessors);
    committedArrival.current = arrival;
    committedNewer.current = hasNewer;
    if (appliedGroups.current === groups && hadNewer === hasNewer) return;
    appliedGroups.current = groups;
    // The newest messages are shown again after the pill or a send asked for them: follow them.
    if (hadNewer && !hasNewer && stick.current.pinned) {
      awaitingNewest.current = false;
      if (slack.current > 0) setSlack(0);
      followNewest();
      reachNewest.current?.();
      return;
    }
    if (growth.fromOthers === 0 && !growth.own) {
      // A projection replacement can lose its old tail key without changing overall height.
      if (stick.current.pinned && !hasNewer && followFrame.current === null) scrollToBottom();
      return;
    }
    // An arrival lands under the list, never under slack.
    if (slack.current > 0) setSlack(0);
    const result = stickOnAppend(stick.current, growth);
    stick.current = result.state;
    if (result.follow && growth.own) followToEnd();
    else if (result.follow) scrollToBottom();
    if (arrival !== null) {
      const arrived = arrival.tailKey === null ? [...arrival.keys] : [...arrival.keys, arrival.tailKey];
      const settled = pruneSettled(settledArrivals.current, arrival.token);
      for (const entry of arrivalsToSettle(arrival.token, arrived, (key) => elements.current.has(key), result.follow)) {
        settled.add(entry);
      }
      settledArrivals.current = settled;
    }
    const viewport = viewportRef.current;
    syncPill(stick.current, viewport === null ? null : metricsOf(viewport));
    if (stick.current.pinned) reachNewest.current?.();
    if (announcedGroup !== null) {
      const text = announceRef.current?.(announcedGroup);
      if (text !== undefined && text !== "") announcer.current?.push(text);
    }
  }, [groups, tailAccessors, arrival, announcedGroup, growth, hasNewer, scrollToBottom, followNewest, followToEnd, syncPill, setSlack]);

  // A page that did not fill the viewport asks for the next one.
  useEffect(() => {
    olderRequested.current = false;
    const viewport = viewportRef.current;
    if (viewport !== null && viewport.clientHeight > 0) requestOlder(metricsOf(viewport));
  }, [groups, hasOlder, olderStatus, requestOlder]);

  // Newer pages: a reader still scrolling down at the bottom gets the next one when one lands.
  useEffect(() => {
    newerRequested.current = false;
    const viewport = viewportRef.current;
    if (viewport !== null && viewport.clientHeight > 0) requestNewer(metricsOf(viewport));
  }, [groups, hasNewer, newerStatus, requestNewer]);

  // The window stopped short of the newest message (an older page trimmed it): stop following
  // the bottom, unless the reader asked for the newest and it is on its way.
  useLayoutEffect(() => {
    if (!hasNewer || awaitingNewest.current || !stick.current.pinned) return;
    stick.current = stickRelease(stick.current);
    const viewport = viewportRef.current;
    syncPill(stick.current, viewport === null ? null : metricsOf(viewport));
  }, [hasNewer, syncPill]);

  // -------------------------------------------------------------------------
  // Jump to a message and its highlight. A key that is not loaded yet clears the
  // current highlight (and so its timer); the jump runs when its page lands.

  const highlightKeyRef = useRef(highlightKey);
  highlightKeyRef.current = highlightKey;
  useEffect(() => {
    const index = highlightKey === null ? -1 : keyIndex.of(highlightKey);
    if (highlightKey === null || index < 0) {
      setHighlight(null);
      return;
    }
    const target = groupKey(groups[index]);
    setHighlight((current) =>
      current !== null && current.key === highlightKey && current.groupKey === target
        ? current
        : { key: highlightKey, groupKey: target },
    );
  }, [highlightKey, groups, groupKey, keyIndex]);

  const highlightEnd = useRef(onHighlightEnd);
  highlightEnd.current = onHighlightEnd;
  // An explicit destination supersedes a saved position and all pending scroll corrections.
  const beginJump = useCallback(() => {
    stopJump();
    stopSettle();
    stopFollow();
    stopGeometryRestore();
    intentAt.current = Number.NEGATIVE_INFINITY;
    restoring.current = false;
    held.current = null;
    anchor.current = null;
    anchorOffset.current = null;
    anchorIndex.current = -1;
    awaitingNewest.current = false;
  }, [stopJump, stopSettle, stopFollow, stopGeometryRestore]);
  const jumpedTo = useRef<string | null>(null);
  // Scrolls once the highlighted group is mounted (it stays mounted while highlighted).
  useLayoutEffect(() => {
    if (highlight === null) {
      jumpedTo.current = null;
      return;
    }
    if (jumpedTo.current === highlight.key) return;
    const viewport = viewportRef.current;
    const element = findRow(listRef.current, highlight.key) ?? elements.current.get(highlight.groupKey) ?? null;
    if (viewport === null || element === null) return;
    jumpedTo.current = highlight.key;
    beginJump();
    stick.current = stickRelease(stick.current);
    cancelJump.current = scrollElementIntoView(viewport, element, reduced.motion, (top, behavior) => {
      if (virtualizer.options.enabled) virtualizer.scrollToOffset(top, { behavior });
      else viewport.scrollTo({ top, behavior });
    });
  });
  useEffect(() => {
    if (highlight === null) {
      stopJump();
      return undefined;
    }
    const timer = window.setTimeout(() => {
      setHighlight(null);
      if (highlightKeyRef.current === highlight.key) highlightEnd.current?.(highlight.key);
    }, HIGHLIGHT_MS);
    return () => window.clearTimeout(timer);
  }, [highlight, stopJump]);
  useEffect(() => stopJump, [stopJump]);

  // -------------------------------------------------------------------------
  // Measuring unwindowed groups for the height cache (the engine's estimates once windowing
  // turns on). A hidden timeline measures 0 and records nothing.

  const measurer = useRef<ResizeObserver | null>(null);
  useEffect(() => {
    if (windowed) return undefined;
    const observer = new ResizeObserver((entries) => {
      const scope = liveScope();
      const visibleHeight = viewportRef.current?.clientHeight ?? 0;
      for (const entry of entries) {
        const element = entry.target as HTMLLIElement;
        const key = element.dataset.key;
        const size = measuredHeight(entry.borderBoxSize[0]?.blockSize, visibleHeight);
        if (key === undefined || size === null) continue;
        heightCache.set(scope, key, Math.round(size));
      }
    });
    for (const element of elements.current.values()) observer.observe(element);
    measurer.current = observer;
    return () => {
      observer.disconnect();
      measurer.current = null;
    };
  }, [windowed, liveScope]);

  const registerItem = useCallback(
    (key: string, element: HTMLLIElement | null) => {
      if (element === null) {
        const previous = elements.current.get(key);
        if (previous !== undefined) measurer.current?.unobserve(previous);
        elements.current.delete(key);
        if (virtualizer.options.enabled) virtualizer.measureElement(null);
        return;
      }
      elements.current.set(key, element);
      if (virtualizer.options.enabled) virtualizer.measureElement(element);
      else measurer.current?.observe(element);
    },
    [virtualizer],
  );

  // -------------------------------------------------------------------------
  // Jump pill. Keyboard focus moves to the newest message once its group is mounted.

  const beginNewest = useCallback(() => {
    beginJump();
    if (highlightKeyRef.current !== null) {
      highlightEnd.current?.(highlightKeyRef.current);
      setHighlight(null);
    }
    awaitingNewest.current = hasNewer;
    stick.current = stickToNewest(stick.current);
    setSlack(0);
    syncPill(stick.current, null);
    remember();
  }, [beginJump, hasNewer, remember, setSlack, syncPill]);

  // A send or a return from the archive notice follows the newest messages.
  const followSeen = useRef(followToken);
  useLayoutEffect(() => {
    if (followSeen.current === followToken) return;
    followSeen.current = followToken;
    beginNewest();
    if (!hasNewer) followNewest();
  }, [followToken, hasNewer, followNewest, beginNewest]);

  useLayoutEffect(remember);
  const pillRef = useRef<HTMLButtonElement>(null);
  function jumpToNewest() {
    pendingFocus.current = pillRef.current !== null && document.activeElement === pillRef.current;
    beginNewest();
    if (hasNewer) {
      onJumpToNewest?.();
      return;
    }
    followToEnd();
    reachNewest.current?.();
  }
  useLayoutEffect(() => {
    // While the newest messages are on their way, the last group is not the newest yet.
    if (!pendingFocus.current || groups.length === 0 || awaitingNewest.current) return;
    const item = elements.current.get(groupKey(groups[groups.length - 1]));
    // A newest group with no message row (a collapsed run) offers its last control instead.
    const row = lastRowOf(item) ?? lastFocusableOf(item);
    if (row === null) return;
    pendingFocus.current = false;
    row.focus({ preventScroll: true });
  });

  // -------------------------------------------------------------------------
  // Render.

  // What the reader's row is held through. Unwindowed, the browser's own anchoring follows the page
  // bands (a skin may collapse the older band while it loads) and only data commits are corrected.
  // Windowed, that anchoring is off, so a band changing height above the reader is corrected too.
  const bandVersion = useMemo(
    () => ({ groups, hasOlder, olderStatus, hasNewer, newerStatus }),
    [groups, hasOlder, olderStatus, hasNewer, newerStatus],
  );
  const anchorVersion = windowed ? bandVersion : groups;
  const setSize = windowed ? groups.length : undefined;
  return (
    <div ref={rootRef} data-scope="timeline" data-part="root" data-message-count={total} data-windowed={windowed ? "" : undefined} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-root">
      <div
        ref={viewportRef}
        data-scope="timeline"
        data-part="viewport"
        onScroll={handleScroll}
        onFocus={(event) => {
          const item = (event.target as HTMLElement).closest<HTMLLIElement>("[data-scope='timeline'][data-part='item']");
          setFocusedKey(item?.dataset.key ?? null);
        }} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-viewport"
      >
        <div ref={contentRef} data-scope="timeline" data-part="content" className="hub-has-scope hub-scope-timeline hub-has-part hub-part-content">
          {hasOlder ? (
            <OlderBand status={olderStatus} copy={olderCopy} onRetry={onLoadOlder} />
          ) : (
            <div data-scope="timeline" data-part="head" className="hub-has-scope hub-scope-timeline hub-has-part hub-part-head">
              {head}
            </div>
          )}
          <AnchorKeeper
            viewportRef={viewportRef}
            listRef={listRef}
            stick={stick}
            dataVersion={anchorVersion}
            onCorrected={syncEngine}
          >
            <ol ref={listRef} data-scope="timeline" data-part="list" aria-label={label} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-list">
              {slices.map((slice) => {
                if (slice.kind === "spacer") {
                  return (
                    <li
                      key={`spacer-${slice.key}`}
                      aria-hidden="true"
                      data-scope="timeline"
                      data-part="spacer"
                      style={{ blockSize: slice.height }} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-spacer"
                    />
                  );
                }
                const group = groups[slice.index];
                const key = groupKey(group);
                const day = days?.[slice.index];
                const opensDay = day !== undefined && (slice.index === 0 || days?.[slice.index - 1].key !== day.key);
                const dayLabel = opensDay ? day.label : null;
                const dayDetail = opensDay ? (day.detail ?? null) : null;
                const arriving =
                  arrival === null || settledArrivals.current.has(`${arrival.token}:${key}`)
                    ? null
                    : arrival.keys.has(key)
                      ? arrivalName(arrival.token, "group")
                      : arrival.tailKey === key
                        ? arrivalName(arrival.token, "tail")
                        : null;
                return (
                  <TimelineItem
                    key={key}
                    itemKey={key}
                    index={slice.index}
                    setSize={setSize}
                    group={group}
                    renderGroup={renderGroup}
                    highlightedKey={highlight !== null && highlight.groupKey === key ? highlight.key : null}
                    dayLabel={dayLabel}
                    dayDetail={dayDetail}
                    newDivider={newDividerKey === key && newDivider !== undefined ? newDivider : null}
                    arriving={arriving}
                    arrivalToken={arriving === null || arrival === null ? 0 : arrival.token}
                    onArrivalEnd={settleArrival}
                    register={registerItem}
                    holdPosition={holdPosition}
                  />
                );
              })}
            </ol>
          </AnchorKeeper>
          {hasNewer && onLoadNewer !== undefined && (
            <OlderBand
              status={newerStatus}
              copy={newerCopy ?? olderCopy}
              onRetry={onLoadNewer}
              edge="newer"
            />
          )}
          <div ref={slackRef} data-scope="timeline" data-part="slack" aria-hidden="true" className="hub-has-scope hub-scope-timeline hub-has-part hub-part-slack" />
        </div>
      </div>
      <button
        ref={pillRef}
        type="button"
        data-scope="timeline"
        data-part="jump"
        data-state={pill.visible || hasNewer ? "open" : "closed"}
        inert={!(pill.visible || hasNewer)}
        onClick={jumpToNewest} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-jump"
      >
        <ArrowDown aria-hidden="true" focusable={false} data-scope="timeline" data-part="jump-icon" className="hub-has-scope hub-scope-timeline hub-has-part hub-part-jump-icon" />
        <span data-scope="timeline" data-part="jump-label" data-type="caption" data-numeric="" className="hub-has-scope hub-scope-timeline hub-has-part hub-part-jump-label">
          {jumpLabel(pill.count)}
        </span>
      </button>
      {arrival !== null && (
        <ArrivalSlot
          key={arrival.token}
          effect={ArrivalEffect}
          elements={elements}
          targetKey={arrival.tailKey ?? lastOf(arrival.keys)}
        />
      )}
    </div>
  );
}
