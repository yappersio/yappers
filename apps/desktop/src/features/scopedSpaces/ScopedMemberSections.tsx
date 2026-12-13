import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { LIST_ANIMATE_MAX } from "../../shared/theme/breakpoints";
import type { ExperienceId } from "../../shared/theme/experiences";
import { EXPERIENCE_SPRINGS } from "../../shared/ui/motion/springs";

import { ScopedMemberRow, type MemberRowContext } from "./ScopedMemberRow";
import {
  memberItemOffsets,
  memberItemSize,
  memberNewKeys,
  memberRowShifts,
  memberStickyHead,
  type MemberHeadItem,
  type MemberListItem,
  type MemberMetrics,
} from "./memberSections";

/** Rows rendered past each edge of the windowed list's viewport. */
const OVERSCAN = 8;
/** The area assumed until it is measured: about a context column's height. */
const FIRST_WINDOW = { width: 0, height: 800 };

/**
 * The members panel's list (design-system 10.4, 5.2): the groups' headings
 * and the member rows at the fixed heights of the applied experience
 * (`memberPanel.metrics`), in one scrolling area that ends with `after` (the
 * banned list). Up to `LIST_ANIMATE_MAX` items render in flow, and a row
 * that moves (someone comes online, a role changes their place) glides to
 * its new place on the experience's spring: the offsets come from the
 * items' indices, never from a layout read. The groups' headings glide with
 * their rows (and a new heading fades in), so a heading never jumps to its
 * place while its rows are still on their way over it. Above that the list
 * windows through `@tanstack/react-virtual` with the current group's heading
 * pinned at the top (the 500-member mandate); nothing animates there. Every
 * size comes from the items and `metrics`, and the virtualizer observes the
 * scrolling area itself, so a note that appears above the list, or a group
 * that grows or vanishes, re-lays the rows without a measurement of ours.
 *
 * The rows on screen are reported (`onShown`) as they change, with whether the
 * list's last rows are among them: the panel asks for those members' newer
 * cards, and loads the next page of members at the end (P-PRESENCE-SCALE
 * section 3).
 *
 * Keyboard: the list is one tab stop with roving focus over the rows
 * (Up, Down, Home, End); Tab from a row reaches that row's tools, then
 * leaves the list.
 */
export function ScopedMemberSections({
  items,
  metrics,
  experience,
  reducedMotion,
  label,
  headLabel,
  context,
  after,
  onShown,
}: {
  items: readonly MemberListItem[];
  metrics: MemberMetrics;
  experience: ExperienceId;
  reducedMotion: boolean;
  label: string;
  headLabel(head: MemberHeadItem): ReactNode;
  context: Omit<MemberRowContext, "register">;
  after?: ReactNode;
  /** The accounts of the rows on screen, and whether the list's last rows are among them. */
  onShown?(accountIds: string[], nearEnd: boolean): void;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const elements = useRef(new Map<string, HTMLElement>());
  const windowed = items.length > LIST_ANIMATE_MAX;
  const offsets = useMemo(() => memberItemOffsets(items, metrics), [items, metrics]);
  const last = items[items.length - 1];
  const total = last === undefined ? 0 : (offsets[offsets.length - 1] ?? 0) + memberItemSize(last, metrics);
  const rowIndexes = useMemo(
    () => items.flatMap((item, index) => (item.kind === "row" ? [index] : [])),
    [items],
  );
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const activeIndex = activeKey === null ? -1 : items.findIndex((item) => item.key === activeKey);
  const tabbableIndex = activeIndex >= 0 ? activeIndex : (rowIndexes[0] ?? -1);
  const pendingFocus = useRef<string | null>(null);

  const register = useCallback((key: string, element: HTMLElement | null) => {
    if (element === null) elements.current.delete(key);
    else elements.current.set(key, element);
    if (element !== null && pendingFocus.current === key) {
      pendingFocus.current = null;
      element.focus();
    }
  }, []);
  const rowContext = useMemo<MemberRowContext>(() => ({ ...context, register }), [context, register]);

  // -- the windowed list ------------------------------------------------------
  const stickyIndex = useRef(-1);
  const rangeExtractor = useCallback(
    (range: Range) => {
      stickyIndex.current = memberStickyHead(items, range.startIndex);
      const indexes = defaultRangeExtractor(range);
      if (stickyIndex.current < 0 || indexes.includes(stickyIndex.current)) return indexes;
      return [stickyIndex.current, ...indexes];
    },
    [items],
  );
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLElement>({
    count: windowed ? items.length : 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: (index) => {
      const item = items[index];
      return item === undefined ? metrics.row : memberItemSize(item, metrics);
    },
    getItemKey: (index) => items[index]?.key ?? index,
    overscan: OVERSCAN,
    // The first window renders before the area is measured, so a panel never opens empty.
    initialRect: FIRST_WINDOW,
    rangeExtractor,
    enabled: windowed,
  });

  // -- FLIP: rows that stay glide from their old offset (in-flow list only) ---
  const previous = useRef<Map<string, number> | null>(null);
  useLayoutEffect(() => {
    const before = previous.current;
    const now = new Map<string, number>();
    items.forEach((item, index) => now.set(item.key, offsets[index] ?? 0));
    previous.current = now;
    if (before === null || windowed || reducedMotion ||
        scrollRef.current?.closest('[data-context-motion="busy"], [data-scope="sheet"][data-state="close"]')) return;
    const spring = EXPERIENCE_SPRINGS[experience].spring;
    const timing = { duration: spring.durationMs, easing: spring.linear };
    const owned: Animation[] = [];
    for (const [key, shift] of memberRowShifts(before, items, offsets)) {
      const row = elements.current.get(key);
      if (row) owned.push(row.animate([{ transform: `translateY(${shift}px)` }, { transform: "none" }], timing));
    }
    for (const key of memberNewKeys(before, items)) {
      const row = elements.current.get(key);
      if (row) owned.push(row.animate([{ opacity: 0 }, { opacity: 1 }], timing));
    }
    if (!owned.length) return;
    // A later list or an exit takes precedence over this reorder. Cancel only
    // its own handles, leaving the virtualizer and avatar effects alone.
    const sheet = scrollRef.current?.closest('[data-scope="sheet"][data-part="content"]');
    const observer = new MutationObserver(stop);
    function stop() {
      observer.disconnect();
      for (const animation of owned) animation.cancel();
    }
    if (sheet) observer.observe(sheet, { attributes: true, attributeFilter: ["data-state"] });
    void Promise.allSettled(owned.map((animation) => animation.finished)).then(() => observer.disconnect());
    return stop;
  }, [experience, items, offsets, reducedMotion, windowed]);

  // -- keyboard ----------------------------------------------------------------
  const focusItem = useCallback(
    (index: number) => {
      const item = items[index];
      if (item === undefined) return;
      setActiveKey(item.key);
      const element = elements.current.get(item.key);
      if (element !== undefined) {
        element.focus();
        return;
      }
      // Windowed and off screen: it mounts once scrolled to, and takes focus then.
      pendingFocus.current = item.key;
      virtualizer.scrollToIndex(index, { align: "auto" });
    },
    [items, virtualizer],
  );

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const target = event.target;
    if (!(target instanceof HTMLElement) || target.dataset.part !== "row") return;
    const at = rowIndexes.indexOf(items.findIndex((item) => item.key === target.dataset.key));
    let next = -1;
    if (event.key === "ArrowDown") next = rowIndexes[Math.min(at + 1, rowIndexes.length - 1)] ?? -1;
    else if (event.key === "ArrowUp") next = rowIndexes[Math.max(at - 1, 0)] ?? -1;
    else if (event.key === "Home") next = rowIndexes[0] ?? -1;
    else if (event.key === "End") next = rowIndexes[rowIndexes.length - 1] ?? -1;
    if (next < 0) return;
    event.preventDefault();
    focusItem(next);
  }

  function onFocus(event: FocusEvent<HTMLDivElement>) {
    const row = event.target.closest<HTMLElement>('[data-scope="space-members"][data-part="row"]');
    const key = row?.dataset.key;
    if (key !== undefined && key !== activeKey) setActiveKey(key);
  }

  /** One item; `offset` places it in the windowed list, `sticky` pins the current heading. */
  function renderItem(item: MemberListItem, index: number, offset?: number, sticky = false) {
    const height = memberItemSize(item, metrics);
    if (item.kind === "head") {
      const style: CSSProperties =
        offset === undefined
          ? { height }
          : sticky
            ? { position: "sticky", top: 0, height }
            : { position: "absolute", top: 0, insetInline: 0, height, transform: `translateY(${offset}px)` };
      return (
        <MemberHead key={item.key} item={item} style={style} sticky={sticky} register={register}>
          {headLabel(item)}
        </MemberHead>
      );
    }
    return (
      <ScopedMemberRow
        key={item.key}
        itemKey={item.key}
        view={item.view}
        height={height}
        avatar={metrics.avatar}
        tabbable={index === tabbableIndex}
        context={rowContext}
        offset={offset}
      />
    );
  }

  const virtualItems = windowed ? virtualizer.getVirtualItems() : [];
  const shownItems = windowed ? virtualItems.map((virtual) => items[virtual.index]) : items;
  const shownAccounts = shownItems.flatMap((item) => (item?.kind === "row" ? [item.view.accountId] : []));
  const lastShown = windowed ? (virtualItems[virtualItems.length - 1]?.index ?? -1) : items.length - 1;
  const nearEnd = lastShown >= items.length - 1 - OVERSCAN;
  const shownKey = `${shownAccounts.join(",")}:${nearEnd}`;
  const reportShown = useRef(onShown);
  reportShown.current = onShown;
  useEffect(() => {
    if (shownAccounts.length > 0) reportShown.current?.(shownAccounts, nearEnd);
    // The key holds every input: an unchanged window reports nothing again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownKey]);
  return (
    <div ref={scrollRef} data-scope="space-members" data-part="scroll" onKeyDown={onKeyDown} onFocus={onFocus}
      className="hub-has-scope hub-scope-space-members hub-has-part hub-part-scroll"
    >
      <div
        role="list"
        aria-label={label}
        data-scope="space-members"
        data-part="list"
        data-windowed={windowed ? "" : undefined}
        style={windowed ? { height: total } : undefined}
        className="hub-has-scope hub-scope-space-members hub-has-part hub-part-list"
      >
        {windowed
          ? virtualItems.map((virtual) => {
              const item = items[virtual.index];
              if (item === undefined) return null;
              const sticky = virtual.index === stickyIndex.current && item.kind === "head";
              return renderItem(item, virtual.index, virtual.start, sticky);
            })
          : items.map((item, index) => renderItem(item, index))}
      </div>
      {after}
    </div>
  );
}

/** One group heading, registered like a row so the list's FLIP moves it with its rows. */
function MemberHead({
  item,
  style,
  sticky,
  register,
  children,
}: {
  item: MemberHeadItem;
  style: CSSProperties;
  sticky: boolean;
  register(key: string, element: HTMLElement | null): void;
  children: ReactNode;
}) {
  const key = item.key;
  const ref = useCallback((element: HTMLElement | null) => register(key, element), [key, register]);
  return (
    <div
      ref={ref}
      role="listitem"
      data-scope="space-members"
      data-part="head"
      data-section={item.section}
      data-first={item.first ? "" : undefined}
      data-sticky={sticky ? "" : undefined}
      style={style}
      className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head"
    >
      <h3 data-scope="space-members" data-part="head-label"
        className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-label"
      >
        {children}
      </h3>
    </div>
  );
}
