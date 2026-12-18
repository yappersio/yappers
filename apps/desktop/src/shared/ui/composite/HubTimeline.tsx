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
// The virtualizer supplies stable coordinates for the windowed groups.
// TimelinePosition owns the reader's pin and offset in both
// modes, including late measurements, remounts and history replacements.

import { measureElement as measureWithEngine, useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown } from "lucide-react";
import { createContext, useContext, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useDecor } from "../../theme/decorSlots";
import { useAppearance } from "../../theme/useAppearance";
import { announceMessage } from "../primitive/liveAnnouncer";
import { TimelinePosition, type NewestAction, type ReaderIntent } from "./timeline/TimelinePosition";
import { readingPosition, rememberPosition } from "./timeline/readingPosition";
import {
  bottomTop,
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
  type Announcer,
  type OlderStatus,
  type ReaderAnchor,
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
  onLoadOlder(): void | Promise<boolean>;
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
  onLoadNewer?(): void | Promise<boolean>;
  /** The newer band's copy. */
  newerCopy?: { loading: string; failed: string; retry: string };
  /** Cancel outstanding history jumps and reload the newest page when detached. */
  onJumpToNewest?(): Promise<boolean>;
  /** The reader's top row (a message key) after they scrolled, or null while following the newest. */
  onReaderRow?(key: string | null): void;
  /** A local send or retry asks to show the newest messages. */
  followRequest?: NewestAction;
  subscribeToSendConfirmation?(listener: () => void): () => void;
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
    followRequest,
    subscribeToSendConfirmation,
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
  const anchorContentTop = useRef<number | null>(null);
  const restorePending = useRef(saved !== undefined);
  const attachOnRestore = useRef(false);
  const elements = useRef(new Map<string, HTMLLIElement>());
  const [pill, setPill] = useState({ visible: false, count: 0 });
  const pillState = useRef(pill);
  const [viewportWidth, setViewportWidth] = useState(0);
  const [listOrigin, setListOrigin] = useState(0);
  const [highlight, setHighlight] = useState<Highlight | null>(null);
  const [focusedKey, setFocusedKey] = useState<string | null>(null);
  /** A keyboard jump to the newest message focuses its last row once that group is mounted. */
  const pendingFocus = useRef(false);
  const tabNavigation = useRef(false);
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
    // A measurement can change the rendered range and resize the list again.
    useAnimationFrameWithResizeObserver: true,
    scrollMargin: listOrigin,
    initialOffset: () => position.stick.lastTop,
    scrollToFn: () => {},
  });
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = () => false;

  // Every key's group, once per data change: renders and scrolls look keys up without walking.
  const keyIndex = useMemo(() => groupIndex(groups, groupKey, messageKeys), [groups, groupKey, messageKeys]);
  const history = useRef({ keyIndex, windowed, tail: null as string | null, oldest: null as string | null, newest: null as string | null });
  const firstGroup = groups[0];
  const lastGroup = groups.at(-1);
  history.current = {
    keyIndex,
    windowed,
    tail: lastGroup === undefined ? null : groupKey(lastGroup),
    oldest: firstGroup === undefined ? null : messageKeys?.(firstGroup)[0] ?? groupKey(firstGroup),
    newest: lastGroup === undefined ? null : messageKeys?.(lastGroup).at(-1) ?? groupKey(lastGroup),
  };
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
  let indexes: number[];
  let listHeight: number | undefined;
  if (windowed) {
    const range = virtualizer.getVirtualItems().map((item) => item.index);
    // The reader's group stays mounted through a data commit, whatever the range, so the
    // snapshot finds its row after an older page lands (also on the commit that turns
    // windowing on); a pending focus keeps the newest group mounted.
    const kept = [...keptIndexes, anchorIndex];
    // The destination itself must have a real height, even if the engine
    // still has the previous range or a tall estimate for the last group.
    if (position.atNewest || pendingFocus.current) kept.push(groups.length - 1);
    // Mounting an estimated group must not shift an already measured row.
    // Allocate the height and place each group in the same coordinate system.
    indexes = mountedIndexes(range, kept, groups.length);
    listHeight = virtualizer.getTotalSize();
  } else {
    indexes = groups.map((_, index) => index);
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
  const readerInput = useRef<ReaderIntent | null>(null);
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
  const olderIntent = useRef(false);
  const newerIntent = useRef(false);
  const olderRequest = useRef<{
    frontier: string | null;
    windowed: boolean;
    loading: boolean;
    settling: boolean;
  } | null>(null);
  const newerRequest = useRef<{ frontier: string | null; loading: boolean } | null>(null);
  const settlingNewer = useRef(false);
  const requestNewer = useCallback((metrics: ScrollMetrics) => {
    const { hasNewer: more, newerStatus: status } = newer.current;
    // The newest messages are on their way back: no page in between.
    if (newerRequest.current || olderRequest.current || loadNewer.current === undefined || position.awaitingNewest ||
        older.current.olderStatus === "loading") return;
    const input = {
      hasNewer: more,
      status,
      distanceFromBottom: distanceFromBottom(metrics),
      clientHeight: metrics.clientHeight,
      downwardIntent: newerIntent.current,
    };
    if (!shouldLoadNewer(input)) return;
    const request = { frontier: history.current.newest, loading: false };
    newerRequest.current = request;
    const clear = () => {
      if (newerRequest.current !== request) return;
      newerRequest.current = null;
      newerIntent.current = false;
    };
    void loadNewer.current()?.then((accepted) => { if (!accepted) clear(); }, clear);
  }, [position]);
  const readerReport = useRef(onReaderRow);
  readerReport.current = onReaderRow;
  const requestNewest = useRef(onJumpToNewest);
  requestNewest.current = onJumpToNewest;
  const reportedRow = useRef<string | null | undefined>(undefined);
  /** Tells the owner the reader's top row when it changed (null while following the newest). */
  const reportReader = useCallback(() => {
    const row = position.atNewest ? null : anchor.current?.row;
    if (row === undefined) return;
    if (row === reportedRow.current) return;
    reportedRow.current = row;
    readerReport.current?.(row);
  }, [position]);

  const requestOlder = useCallback((metrics: ScrollMetrics) => {
    const { hasOlder: more, olderStatus: status } = older.current;
    if (position.awaitingNewest || olderRequest.current || newerRequest.current || !metrics.clientHeight ||
        newer.current.newerStatus === "loading") return;
    if (newer.current.hasNewer && newerIntent.current &&
        distanceFromBottom(metrics) <= metrics.clientHeight) return;
    if (position.restoring && position.stick.lastTop > 0 && metrics.scrollHeight > metrics.clientHeight) return;
    const { scrollTop, clientHeight } = metrics;
    const input = { hasOlder: more, status, scrollTop, clientHeight };
    if (!shouldLoadOlder(input) || (!olderIntent.current && metrics.scrollHeight > clientHeight)) return;
    olderIntent.current = false;
    const request = { frontier: history.current.oldest, windowed: history.current.windowed,
      loading: false, settling: false };
    olderRequest.current = request;
    const clear = () => {
      if (olderRequest.current === request) olderRequest.current = null;
    };
    void loadOlder.current()?.then((accepted) => { if (!accepted) clear(); }, clear);
  }, [position]);

  const clearAnchor = useCallback(() => {
    anchor.current = null;
    anchorOffset.current = null;
    anchorContentTop.current = null;
    held.current = null;
  }, []);

  const captureAnchor = useCallback((viewport: HTMLElement, list: HTMLElement) => {
    const found = firstVisibleRow(viewport, list);
    if (!found || found.offset >= viewport.clientHeight) {
      clearAnchor();
      return;
    }
    const { row, group, index } = found.anchor;
    anchor.current = { row, group, fromEnd: groupCount.current - 1 - index };
    anchorOffset.current = found.offset;
    anchorContentTop.current = viewport.scrollTop + found.offset;
  }, [clearAnchor]);

  const leaveNewest = useCallback(() => {
    if (!position.awaitingNewest && !position.followingWriter) return;
    position.release();
    pendingFocus.current = false;
  }, [position]);

  const measurementsPending = useCallback((list: HTMLElement, height = virtualizer.getTotalSize()) => {
    const boxes = virtualizer.measurementsCache;
    return Math.abs(list.offsetHeight - height) > 1 ||
      [...elements.current.values()].some((element) => {
        const box = boxes[Number(element.dataset.index)];
        return !box || Math.abs(element.offsetHeight - box.size) > 1;
      });
  }, [virtualizer]);

  // The saved row is a measurement from before the change. Compare it once
  // against layout after the commit, then remember the resulting offset.
  const reconcile = useCallback((scrollEvent = false) => {
    const viewport = viewportRef.current;
    const list = listRef.current;
    if (!viewport || !list) return;
    const now = performance.now();
    const wasPinned = position.atNewest;
    const previous = position.stick.lastTop;
    const rawTop = viewport.scrollTop;
    // Pressing the scrollbar may start a drag. A press alone leaves follow active.
    if (scrollEvent && readerInput.current === "either" &&
        Math.abs(rawTop - Math.min(previous, bottomTop(viewport))) >= 0.5) {
      leaveNewest();
    }
    const hold = held.current;
    const row = anchor.current && findRow(list, anchor.current.row);
    const olderPage = olderRequest.current;
    const prepend = olderPage !== null && olderPage.frontier !== history.current.oldest;
    if (olderPage !== null && !prepend) olderPage.windowed = history.current.windowed;
    const windowingReset = prepend && olderPage.windowed !== history.current.windowed;
    const keepPrependAnchor = row !== null && prepend;
    const offset = (element: HTMLElement) =>
      element.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
    let restoreGroup: HTMLElement | undefined;
    if (restorePending.current && groupCount.current > 0 && viewport.clientHeight > 0) {
      restorePending.current = false;
      const retainedGroup = anchor.current !== null && saved !== undefined && saved.tail?.key === history.current.tail &&
        saved.hasNewer === newer.current.hasNewer && history.current.keyIndex.ofGroup(anchor.current.group) >= 0;
      if (!row && retainedGroup && anchor.current !== null) restoreGroup = elements.current.get(anchor.current.group);
      if (!row && restoreGroup === undefined) {
        clearAnchor();
        if (newer.current.hasNewer) {
          attachOnRestore.current = true;
          position.release();
        } else position.follow();
      }
    }
    // Decide once, when the final page has replaced the newer band at its measured height.
    const settledNewer = settlingNewer.current && (!virtualizer.options.enabled || !measurementsPending(list));
    const result = position.reconcile(
      viewport, groupCount.current, readerInput.current, cancelJump.current !== null,
      () => {
        if (restoreGroup !== undefined) return offset(restoreGroup);
        if (hold?.element.isConnected) return offset(hold.element) - hold.offset;
        return row && anchorOffset.current !== null ? offset(row) - anchorOffset.current : null;
      },
      () => row && anchorContentTop.current !== null ? rawTop + offset(row) - anchorContentTop.current : null,
      windowingReset,
      settledNewer,
    );
    if (settledNewer || result === "hidden" || position.atNewest) settlingNewer.current = false;
    if (result === "hidden") return;
    if (result === "moved" && !cancelJump.current) {
      if (rawTop > previous) {
        newerIntent.current = true;
        olderIntent.current = false;
      } else if (rawTop < previous) {
        newerIntent.current = false;
        settlingNewer.current = false;
        if (!olderRequest.current) olderIntent.current = true;
      }
    }
    // Keep the saved row through layout changes. Capture a new row after the
    // combined layout correction and reader movement.
    if (position.atNewest) clearAnchor();
    else if (!position.awaitingNewest && (!keepPrependAnchor && result === "moved" || !row || hold?.element.isConnected)) {
      captureAnchor(viewport, list);
    } else if (row && !position.awaitingNewest) {
      const rowOffset = offset(row);
      if (result === "moved") anchorOffset.current = rowOffset;
      anchorContentTop.current = viewport.scrollTop + rowOffset;
    }
    remember();
    const metrics = metricsOf(viewport);
    syncPill(position.stick, metrics);
    reportReader();
    if (!wasPinned && position.atNewest) {
      if (result === "moved" && !cancelJump.current) {
        olderIntent.current = false;
        olderRequest.current = null;
        void requestNewest.current?.().catch(() => undefined);
      }
      reachNewest.current?.();
    }
    if (scrollEvent) {
      if (now - gestureAt.current <= READER_INTENT_MS) markScrolling();
      requestOlder(metrics);
      requestNewer(metrics);
    }
  }, [position, saved, leaveNewest, clearAnchor, captureAnchor, remember, syncPill, reportReader, markScrolling,
    requestOlder, requestNewer, virtualizer, measurementsPending]);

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

  // Watch content, viewport, and the last virtual group. The last group's
  // overflow can grow before the engine updates the fixed-height list.
  const geometryObserver = useRef<ResizeObserver | null>(null);
  const observedLastGroup = useRef<HTMLElement | null>(null);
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
    let measureFrame: number | null = null;
    const observer = new ResizeObserver(() => {
      position.resizePinned(viewport, readerInput.current);
      if (measureFrame !== null) return;
      measureFrame = requestAnimationFrame(() => {
        measureFrame = null;
        measure();
      });
    });
    observer.observe(viewport);
    observer.observe(content);
    geometryObserver.current = observer;
    let touchY: number | undefined;
    const intent = (event: Event) => {
      const now = performance.now();
      gestureAt.current = event.type === "pointerdown" ? Number.NEGATIVE_INFINITY : now;
      stopJump();
      held.current = null;
      // At an edge the gesture itself may be the only event.
      let direction: ReaderIntent = "either";
      let wheelDelta = 0;
      if (event.type === "wheel") {
        const wheel = event as WheelEvent;
        if (wheel.deltaY !== 0) direction = wheel.deltaY > 0 ? "down" : "up";
        if (wheel.deltaMode === 0) wheelDelta = wheel.deltaY;
      }
      if (event.type === "keydown") {
        const key = event as KeyboardEvent;
        const down = ["End", "PageDown", "ArrowDown"].includes(key.key) || (key.key === " " && !key.shiftKey);
        direction = down ? "down" : "up";
      }
      if (event.type === "touchstart" || event.type === "touchmove") {
        const y = (event as TouchEvent).touches[0]?.clientY;
        if (event.type === "touchmove" && y !== undefined && touchY !== undefined && y !== touchY) {
          direction = y < touchY ? "down" : "up";
        }
        touchY = y;
      }
      position.noteWheel(wheelDelta, viewport.scrollTop);
      readerInput.current = direction;
      if (direction !== "either") leaveNewest();
      if (direction === "up") settlingNewer.current = false;
      if (direction === "up" && !olderRequest.current) olderIntent.current = true;
      else if (direction !== "up") olderIntent.current = false;
      newerIntent.current = direction === "down";
      if (direction === "up") requestOlder(metricsOf(viewport));
      if (newerIntent.current) requestNewer(metricsOf(viewport));
    };
    const navigation = (event: KeyboardEvent) => {
      tabNavigation.current = event.key === "Tab";
      if (isNavigationKey(event) && viewport.contains(document.activeElement)) intent(event);
    };
    const inputs = ["wheel", "pointerdown", "touchstart", "touchmove"];
    for (const kind of inputs) viewport.addEventListener(kind, intent, { capture: true, passive: true });
    window.addEventListener("keydown", navigation, true);
    readerInput.current = null;
    newerIntent.current = false;
    olderIntent.current = false;
    measure();
    if (position.atNewest && !position.restoring) reachNewest.current?.();
    return () => {
      position.restoring = true;
      stopJump();
      observer.disconnect();
      geometryObserver.current = null;
      observedLastGroup.current = null;
      if (measureFrame !== null) cancelAnimationFrame(measureFrame);
      for (const kind of inputs) viewport.removeEventListener(kind, intent, true);
      window.removeEventListener("keydown", navigation, true);
      endScrolling();
    };
  }, [position, leaveNewest, reconcile, requestOlder, requestNewer, stopJump, endScrolling]);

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
      settlingNewer.current = !hasNewer && newerRequest.current !== null && newerIntent.current;
      if (position.atNewest) reachNewest.current?.();
      return;
    }
    if (growth.fromOthers === 0 && !growth.own) return;
    if (growth.own) {
      stopJump();
      readerInput.current = null;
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
  const beginJump = useCallback((keepAnchor = false) => {
    stopJump();
    readerInput.current = null;
    tabNavigation.current = false;
    newerIntent.current = false;
    olderIntent.current = false;
    if (!keepAnchor) clearAnchor();
    settlingNewer.current = false;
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

  const beginNewest = useCallback((kind: NewestAction["kind"] = "jump") => {
    const detached = newer.current.hasNewer;
    beginJump(detached);
    if (highlightKeyRef.current !== null) {
      highlightEnd.current?.(highlightKeyRef.current);
      setHighlight(null);
    }
    const request = {};
    olderRequest.current = null;
    position.follow(detached ? request : null, kind === "send");
    if (onJumpToNewest !== undefined) {
      void onJumpToNewest().then((attached) => {
        if (!position.finishNewest(request, attached)) return;
        if (!attached) pendingFocus.current = false;
        reconcile();
      }, () => {
        if (!position.finishNewest(request, false)) return;
        pendingFocus.current = false;
        reconcile();
      });
    } else if (detached) position.finishNewest(request, false);
    reconcile();
  }, [beginJump, onJumpToNewest, position, reconcile]);

  // A send or a return from the archive notice follows the newest messages.
  const followSeen = useRef(followRequest);
  useLayoutEffect(() => {
    if (followSeen.current === followRequest) return;
    followSeen.current = followRequest;
    if (followRequest !== undefined) beginNewest(followRequest.kind);
  }, [followRequest, beginNewest]);
  useLayoutEffect(() => subscribeToSendConfirmation?.(() => {
    if (position.followingWriter) beginNewest("send");
  }), [beginNewest, position, subscribeToSendConfirmation]);

  // Includes virtual measurements even if the outer box kept its size.
  useLayoutEffect(() => {
    reconcile();
    const observer = geometryObserver.current;
    const lastGroupElement = windowed && !hasNewer && history.current.tail !== null
      ? elements.current.get(history.current.tail) ?? null
      : null;
    if (observer !== null && observedLastGroup.current !== lastGroupElement) {
      if (observedLastGroup.current !== null) observer.unobserve(observedLastGroup.current);
      observedLastGroup.current = lastGroupElement;
      if (lastGroupElement !== null) observer.observe(lastGroupElement, { box: "border-box" });
    }
    if (attachOnRestore.current) {
      attachOnRestore.current = false;
      beginNewest();
      return;
    }
    const olderPage = olderRequest.current;
    if (olderPage !== null) {
      if (olderStatus === "loading") olderPage.loading = true;
      else if (!olderPage.settling &&
          (olderPage.loading || olderStatus === "error" || olderPage.frontier !== history.current.oldest || !hasOlder)) {
        olderPage.settling = true;
        let measured: { height: number; anchorTop: number | null } | undefined;
        const settlePrepend = () => {
          if (olderRequest.current !== olderPage) return;
          reconcile();
          const viewport = viewportRef.current;
          const list = listRef.current;
          if (viewport !== null && list !== null && viewport.clientHeight > 0 && !position.restoring &&
              !position.atNewest && !position.awaitingNewest) {
            if (virtualizer.options.enabled) {
              // A first offset correction can mount a different range. Keep
              // the old anchor until those rows' measurements reach the DOM.
              const height = virtualizer.getTotalSize();
              const anchorTop = anchorContentTop.current;
              if (measurementsPending(list, height) || measured?.height !== height || measured?.anchorTop !== anchorTop) {
                measured = { height, anchorTop };
                requestAnimationFrame(settlePrepend);
                return;
              }
            }
            captureAnchor(viewport, list);
            remember();
            reportReader();
          }
          olderRequest.current = null;
          if (!viewport) return;
          const metrics = metricsOf(viewport);
          requestOlder(metrics);
          requestNewer(metrics);
        };
        requestAnimationFrame(settlePrepend);
      }
    }
    const newerPage = newerRequest.current;
    if (newerPage !== null) {
      if (newerStatus === "loading") newerPage.loading = true;
      else if (newerPage.loading || newerStatus === "error" || newerPage.frontier !== history.current.newest || !hasNewer) {
        newerRequest.current = null;
        if (newerPage.frontier === history.current.newest || newerStatus === "error" || !hasNewer) newerIntent.current = false;
      }
    }
    const viewport = viewportRef.current;
    if (viewport !== null) {
      const metrics = metricsOf(viewport);
      requestOlder(metrics);
      requestNewer(metrics);
    }
  });
  const pillRef = useRef<HTMLButtonElement>(null);
  function jumpToNewest() {
    pendingFocus.current = pillRef.current !== null && document.activeElement === pillRef.current;
    beginNewest();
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
          if (tabNavigation.current) {
            tabNavigation.current = false;
            readerInput.current = "either";
            if (position.awaitingNewest || position.followingWriter) {
              position.release();
              pendingFocus.current = false;
            }
          }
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
          <ol ref={listRef} data-scope="timeline" data-part="list" aria-label={label}
            style={windowed ? { position: "relative", blockSize: listHeight } : undefined}
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-list">
            {indexes.map((index) => {
              const group = groups[index];
              const key = groupKey(group);
              const day = days?.[index];
              const opensDay = day !== undefined && (index === 0 || days?.[index - 1].key !== day.key);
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
                  index={index}
                  first={index === 0}
                  newest={index === groups.length - 1 && !hasNewer}
                  top={windowed ? (virtualizer.measurementsCache[index]?.start ?? listOrigin) - listOrigin : undefined}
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
