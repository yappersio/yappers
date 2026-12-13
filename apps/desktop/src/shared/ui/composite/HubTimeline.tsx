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
// Groups stay in flow with spacers for unmounted ranges. The virtualizer supplies
// sizes and indexes. TimelinePosition owns the reader's pin and offset in both
// modes, including late measurements, remounts and history replacements.

import { measureElement as measureWithEngine, useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown } from "lucide-react";
import { createContext, useContext, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useDecor } from "../../theme/decorSlots";
import { useAppearance } from "../../theme/useAppearance";
import { announceMessage } from "../primitive/liveAnnouncer";
import { TimelinePosition } from "./timeline/TimelinePosition";
import { readingPosition, rememberPosition } from "./timeline/readingPosition";
import {
  distanceFromBottom,
  tailGrowth,
  tailMark,
  type ScrollMetrics,
  type StickState,
  type TailMark,
} from "./stickToBottom";
import {
  findRow,
  firstVisibleRow,
  isNavigationKey,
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
  /** Cancel outstanding history jumps and reload the newest page when detached. */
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
  const [position] = useState(() => new TimelinePosition(saved?.stick, hasNewer));
  const anchor = useRef<ReaderAnchor | null>(saved?.anchor ?? null);
  const anchorOffset = useRef<number | null>(saved?.offset ?? null);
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
    if (scrollScope === undefined || position.restoring) return;
    rememberPosition(scrollScope, {
      stick: position.stick, anchor: anchor.current,
      offset: anchorOffset.current, tail: committedTail.current, hasNewer: committedNewer.current,
    });
  }, [scrollScope, position]);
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
  // The engine measures rows and chooses a range. It never scrolls the viewport.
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
      return size;
    },
    overscan: OVERSCAN_GROUPS,
    scrollMargin: listOrigin,
    initialOffset: () => position.stick.lastTop,
    scrollToFn: () => {},
  });
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = () => false;
  const renderedRange = useRef<{ startIndex: number; endIndex: number } | null>(null);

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
  const anchorIndex = resolveAnchorIndex(keyIndex, anchor.current);
  let slices: WindowSlice[];
  if (windowed) {
    const range = virtualizer.getVirtualItems().map((item) => item.index);
    const engineRange = virtualizer.calculateRange();
    renderedRange.current = engineRange === null ? null : { startIndex: engineRange.startIndex, endIndex: engineRange.endIndex };
    // The reader's group stays mounted through a data commit, whatever the range, so the
    // snapshot finds its row after an older page lands (also on the commit that turns
    // windowing on); a pending focus keeps the newest group mounted.
    const kept = [...keptIndexes, anchorIndex];
    // The destination itself must have a real height, even if the engine
    // still has the previous range or a tall estimate for the last group.
    if (position.atNewest || pendingFocus.current) kept.push(groups.length - 1);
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

  const syncPill = useCallback((state: StickState, metrics: ScrollMetrics) => {
    const far = distanceFromBottom(metrics) > 2 * metrics.clientHeight;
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
  // Only downward motion requests history below us. A click or an older
  // prepend near the bottom must not start paging in the opposite direction.
  const downAt = useRef(Number.NEGATIVE_INFINITY);
  const newerRequested = useRef(false);
  const requestNewer = useCallback((metrics: ScrollMetrics) => {
    const { hasNewer: more, newerStatus: status } = newer.current;
    // The newest messages are on their way back: no page in between.
    if (newerRequested.current || loadNewer.current === undefined || position.awaitingNewest ||
        older.current.olderStatus === "loading") return;
    const input = {
      hasNewer: more,
      status,
      distanceFromBottom: distanceFromBottom(metrics),
      clientHeight: metrics.clientHeight,
      sinceIntentMs: performance.now() - downAt.current,
    };
    if (!shouldLoadNewer(input)) return;
    newerRequested.current = true;
    loadNewer.current();
  }, [position]);
  const readerReport = useRef(onReaderRow);
  readerReport.current = onReaderRow;
  const reportedRow = useRef<string | null | undefined>(undefined);
  /** Tells the owner the reader's top row when it changed (null while following the newest). */
  const reportReader = useCallback(() => {
    const row = position.atNewest ? null : anchor.current?.row;
    if (row === undefined) return;
    if (row === reportedRow.current) return;
    reportedRow.current = row;
    readerReport.current?.(row);
  }, [position]);

  // One request per page: cleared when the groups or the status change.
  const olderRequested = useRef(false);
  const requestOlder = useCallback((metrics: ScrollMetrics) => {
    const { hasOlder: more, olderStatus: status } = older.current;
    if (position.awaitingNewest || olderRequested.current || !metrics.clientHeight ||
        newer.current.newerStatus === "loading") return;
    if (newer.current.hasNewer && performance.now() - downAt.current <= READER_INTENT_MS &&
        distanceFromBottom(metrics) <= metrics.clientHeight) return;
    if (position.restoring && position.stick.lastTop > 0 && metrics.scrollHeight > metrics.clientHeight) return;
    const { scrollTop, clientHeight } = metrics;
    const input = { hasOlder: more, status, scrollTop, clientHeight };
    if (!shouldLoadOlder(input)) return;
    olderRequested.current = true;
    loadOlder.current();
  }, [position]);

  // Commit the actual DOM offset to the range calculation, including a clamp or a
  // correction that has not dispatched its native scroll event yet.
  const syncEngine = useCallback((top: number) => {
    if (!virtualizer.options.enabled || virtualizer.scrollOffset === top) return;
    virtualizer.scrollOffset = top;
    const range = virtualizer.calculateRange();
    const shown = renderedRange.current;
    if (range && (!shown || range.startIndex !== shown.startIndex || range.endIndex !== shown.endIndex)) {
      rerender((count) => count + 1);
    }
  }, [virtualizer]);

  const clearAnchor = useCallback(() => {
    anchor.current = null;
    anchorOffset.current = null;
    held.current = null;
  }, []);

  // The saved row is a measurement from before the change. Compare it once
  // against layout after the commit, then remember the resulting offset.
  const reconcile = useCallback((scrollEvent = false) => {
    const viewport = viewportRef.current;
    const list = listRef.current;
    if (!viewport || !list) return;
    const now = performance.now();
    const wasPinned = position.atNewest;
    const previous = position.stick.lastTop;
    const hold = held.current;
    const row = anchor.current && findRow(list, anchor.current.row);
    const offset = (element: HTMLElement) =>
      element.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
    const result = position.reconcile(
      viewport, groupCount.current, now - intentAt.current <= READER_INTENT_MS, cancelJump.current !== null,
      () => {
        if (hold?.element.isConnected) return offset(hold.element) - hold.offset;
        return row && anchorOffset.current !== null ? offset(row) - anchorOffset.current : null;
      },
    );
    if (result === "hidden") return;
    if (result === "moved" && !cancelJump.current) {
      downAt.current = position.stick.lastTop > previous ? now : Number.NEGATIVE_INFINITY;
    }
    syncEngine(position.stick.lastTop);
    if (position.stick.pinned) clearAnchor();
    else {
      const found = firstVisibleRow(viewport, list);
      if (found && found.offset < viewport.clientHeight) {
        const { row, group, index } = found.anchor;
        anchor.current = { row, group, fromEnd: groupCount.current - 1 - index };
        anchorOffset.current = found.offset;
      } else if (result === "moved" || !row) clearAnchor();
    }
    remember();
    const metrics = metricsOf(viewport);
    syncPill(position.stick, metrics);
    reportReader();
    if (!wasPinned && position.atNewest) reachNewest.current?.();
    if (scrollEvent) {
      if (now - gestureAt.current <= READER_INTENT_MS) markScrolling();
      requestOlder(metrics);
      requestNewer(metrics);
    }
  }, [position, syncEngine, clearAnchor, remember, syncPill, reportReader, markScrolling, requestOlder, requestNewer]);

  // A collapsed run can keep its control in place up to the real end of
  // the list. Never manufacture scrollable space below the final message.
  const holdPosition = useCallback((element: HTMLElement) => {
    const viewport = viewportRef.current;
    if (!viewport) return;
    position.release();
    const hold = { element, offset: element.getBoundingClientRect().top - viewport.getBoundingClientRect().top };
    held.current = hold;
    requestAnimationFrame(() => {
      if (held.current !== hold) return;
      reconcile();
      held.current = null;
    });
  }, [position, reconcile]);

  // The content observer covers media, fonts and embeds. The viewport observer
  // covers the composer and resizing the window. Both feed the same correction.
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    const content = contentRef.current;
    const list = listRef.current;
    if (!viewport || !content || !list) return;
    const measure = () => {
      if (!viewport.clientHeight) {
        position.restoring = true;
        return;
      }
      setViewportWidth(viewport.clientWidth);
      setListOrigin(list.offsetTop);
      reconcile();
      requestOlder(metricsOf(viewport));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(viewport);
    observer.observe(content);
    let touchY: number | undefined;
    const intent = (event: Event) => {
      intentAt.current = performance.now();
      gestureAt.current = event.type === "pointerdown" ? Number.NEGATIVE_INFINITY : intentAt.current;
      stopJump();
      held.current = null;
      // At an edge the gesture itself may be the only event.
      let down = false;
      if (event.type === "wheel") down = (event as WheelEvent).deltaY > 0;
      if (event.type === "keydown") {
        const key = event as KeyboardEvent;
        down = ["End", "PageDown", "ArrowDown"].includes(key.key) || (key.key === " " && !key.shiftKey);
      }
      if (event.type === "touchstart" || event.type === "touchmove") {
        const y = (event as TouchEvent).touches[0]?.clientY;
        down = event.type === "touchmove" && y !== undefined && touchY !== undefined && y < touchY;
        touchY = y;
      }
      downAt.current = down ? intentAt.current : Number.NEGATIVE_INFINITY;
      if (down) requestNewer(metricsOf(viewport));
    };
    const navigation = (event: KeyboardEvent) => {
      if (isNavigationKey(event) && viewport.contains(document.activeElement)) intent(event);
    };
    const inputs = ["wheel", "pointerdown", "touchstart", "touchmove"];
    for (const kind of inputs) viewport.addEventListener(kind, intent, { capture: true, passive: true });
    window.addEventListener("keydown", navigation, true);
    intentAt.current = downAt.current = Number.NEGATIVE_INFINITY;
    measure();
    if (position.atNewest && !position.restoring) reachNewest.current?.();
    return () => {
      position.restoring = true;
      stopJump();
      observer.disconnect();
      for (const kind of inputs) viewport.removeEventListener(kind, intent, true);
      window.removeEventListener("keydown", navigation, true);
      endScrolling();
    };
  }, [position, reconcile, requestOlder, requestNewer, stopJump, endScrolling]);

  // A reveal or the first windowed commit can reuse existing item nodes.
  useLayoutEffect(() => {
    if (!windowed) return;
    for (const element of elements.current.values()) virtualizer.measureElement(element);
  }, [windowed, virtualizer]);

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
    position.windowChanged(hasNewer);
    if (hadNewer || hasNewer) {
      if (position.atNewest) reachNewest.current?.();
      return;
    }
    if (growth.fromOthers === 0 && !growth.own) return;
    if (growth.own) {
      stopJump();
      intentAt.current = Number.NEGATIVE_INFINITY;
      clearAnchor();
    }
    const follow = position.append(growth);
    if (arrival !== null) {
      const arrived = arrival.tailKey === null ? [...arrival.keys] : [...arrival.keys, arrival.tailKey];
      const settled = pruneSettled(settledArrivals.current, arrival.token);
      for (const entry of arrivalsToSettle(arrival.token, arrived, (key) => elements.current.has(key), follow)) {
        settled.add(entry);
      }
      settledArrivals.current = settled;
    }
    if (position.atNewest) reachNewest.current?.();
    if (announcedGroup !== null) {
      const text = announceRef.current?.(announcedGroup);
      if (text !== undefined && text !== "") announcer.current?.push(text);
    }
  }, [groups, tailAccessors, arrival, announcedGroup, growth, hasNewer, position, stopJump, clearAnchor]);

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
  }, [groups, hasNewer, olderStatus, newerStatus, requestNewer]);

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
    intentAt.current = downAt.current = Number.NEGATIVE_INFINITY;
    clearAnchor();
  }, [stopJump, clearAnchor]);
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
    position.release();
    cancelJump.current = scrollElementIntoView(viewport, element, reduced.motion, (top, behavior) => {
      viewport.scrollTo({ top, behavior });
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
    position.follow();
    reconcile();
  }, [beginJump, position, reconcile]);

  // A send or a return from the archive notice follows the newest messages.
  const followSeen = useRef(followToken);
  useLayoutEffect(() => {
    if (followSeen.current === followToken) return;
    followSeen.current = followToken;
    beginNewest();
  }, [followToken, beginNewest]);

  // Includes virtual range and spacer changes, even if the outer box kept its size.
  useLayoutEffect(() => { reconcile(); });
  const pillRef = useRef<HTMLButtonElement>(null);
  function jumpToNewest() {
    pendingFocus.current = pillRef.current !== null && document.activeElement === pillRef.current;
    beginNewest();
    onJumpToNewest?.();
    if (!hasNewer) reachNewest.current?.();
  }
  useLayoutEffect(() => {
    // While the newest messages are on their way, the last group is not the newest yet.
    if (!pendingFocus.current || groups.length === 0 || position.awaitingNewest) return;
    const item = elements.current.get(groupKey(groups[groups.length - 1]));
    // A newest group with no message row (a collapsed run) offers its last control instead.
    const row = lastRowOf(item) ?? lastFocusableOf(item);
    if (row === null) return;
    pendingFocus.current = false;
    row.focus({ preventScroll: true });
  });

  // -------------------------------------------------------------------------
  // Render.

  const setSize = windowed ? groups.length : undefined;
  return (
    <div ref={rootRef} data-scope="timeline" data-part="root" data-message-count={total} data-windowed={windowed ? "" : undefined} className="hub-has-scope hub-scope-timeline hub-has-part hub-part-root">
      <div
        ref={viewportRef}
        data-scope="timeline"
        data-part="viewport"
        onScrollCapture={(event) => {
          if (event.target === event.currentTarget) reconcile(true);
        }}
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
          {hasNewer && onLoadNewer !== undefined && (
            <OlderBand
              status={newerStatus}
              copy={newerCopy ?? olderCopy}
              onRetry={onLoadNewer}
              edge="newer"
            />
          )}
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
