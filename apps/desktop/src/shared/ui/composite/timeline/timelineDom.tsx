// DOM side of `HubTimeline` (design-system 6.46): the anchoring snapshot and
// the helpers that read or scroll the viewport. Called from event handlers,
// effects and the snapshot phase only, never during render.

import { Component, type ReactNode, type RefObject } from "react";

import type { ScrollMetrics, StickState } from "../stickToBottom";
import { centredTop, firstIndexBelow, jumpPlan, type ReaderAnchor } from "../timelineWindow";

const ROW_SELECTOR = "[data-scope='message-row'][data-part='row']";
const ITEM_SELECTOR = "[data-scope='timeline'][data-part='item']";

export function metricsOf(viewport: HTMLElement): ScrollMetrics {
  return { scrollTop: viewport.scrollTop, scrollHeight: viewport.scrollHeight, clientHeight: viewport.clientHeight };
}

export function findRow(list: HTMLElement | null, key: string): HTMLElement | null {
  if (list === null) return null;
  return list.querySelector<HTMLElement>(`${ROW_SELECTOR}[data-key="${CSS.escape(key)}"]`);
}

/** Whether any part of an element shows inside the viewport. */
export function inView(element: HTMLElement, viewport: HTMLElement): boolean {
  const box = element.getBoundingClientRect();
  const frame = viewport.getBoundingClientRect();
  return box.bottom > frame.top && box.top < frame.bottom;
}

const NAVIGATION_KEYS = new Set(["PageUp", "PageDown", "ArrowUp", "ArrowDown", "Home", "End", " "]);

/** A key that scrolls a scroller (outside a text field, where it edits instead). */
export function isNavigationKey(event: KeyboardEvent): boolean {
  if (!NAVIGATION_KEYS.has(event.key)) return false;
  const target = event.target;
  if (!(target instanceof HTMLElement)) return true;
  return !(target.isContentEditable || target.closest("input, textarea, select") !== null);
}

/** The last row inside one group's list item. */
export function lastRowOf(item: HTMLElement | undefined): HTMLElement | null {
  if (item === undefined) return null;
  const rows = item.querySelectorAll<HTMLElement>(ROW_SELECTOR);
  return rows.item(rows.length - 1);
}

const FOCUSABLE_SELECTOR =
  "button:not([disabled]), a[href], input:not([disabled]), [tabindex]:not([tabindex='-1'])";

/** The last focusable control inside one group's list item (a group with no message row). */
export function lastFocusableOf(item: HTMLElement | undefined): HTMLElement | null {
  if (item === undefined) return null;
  const controls = item.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR);
  return controls.item(controls.length - 1);
}

export interface RowOffset {
  /** The row and its group; `fromEnd` is filled in by the timeline, which knows the group count. */
  anchor: Omit<ReaderAnchor, "fromEnd"> & { index: number };
  /** The row's top relative to the viewport's top edge. */
  offset: number;
}

/** The first row below the viewport's top edge, found by binary search over the mounted rows. */
export function firstVisibleRow(viewport: HTMLElement, list: HTMLElement): RowOffset | null {
  const rows = list.querySelectorAll<HTMLElement>(ROW_SELECTOR);
  const top = viewport.getBoundingClientRect().top;
  const first = firstIndexBelow(rows.length, (at) => rows[at].getBoundingClientRect().bottom, top);
  if (first < 0) return null;
  const row = rows[first];
  const key = row.dataset.key;
  const item = row.closest<HTMLElement>(ITEM_SELECTOR);
  const group = item?.dataset.key;
  const index = Number(item?.dataset.index);
  if (key === undefined || group === undefined || !Number.isInteger(index)) return null;
  return { anchor: { row: key, group, index }, offset: row.getBoundingClientRect().top - top };
}

/** Frames a jump keeps re-centring its element while rows on the way are measured. */
const JUMP_SETTLE_FRAMES = 90;
/** The scroll position is resting once it held for this many frames. */
const JUMP_QUIET_FRAMES = 3;

/**
 * Scrolls an element to the centre (design-system 6.46): smoothly for three
 * viewports or fewer, else an instant teleport to one viewport short and a
 * smooth last viewport on the next frame. Returns a cancel for its frames.
 * `scrollTo` performs the scroll (the windowing engine's own, while windowed,
 * so its size corrections never cut a smooth scroll short). Windowed, the rows
 * between were never measured and their real heights move the element as they
 * mount: once the scroll rests, the element is centred again where it ended
 * up off-centre (bounded at 90 frames).
 */
export function scrollElementIntoView(
  viewport: HTMLElement,
  element: HTMLElement,
  reducedMotion: boolean,
  scrollTo: (top: number, behavior: ScrollBehavior) => void,
): () => void {
  const target = () => {
    const box = element.getBoundingClientRect();
    return centredTop({
      scrollTop: viewport.scrollTop,
      elementTop: box.top - viewport.getBoundingClientRect().top,
      elementHeight: box.height,
      clientHeight: viewport.clientHeight,
      scrollHeight: viewport.scrollHeight,
    });
  };
  let frame: number | null = null;
  let frames = 0;
  let quiet = 0;
  let last = Number.NaN;
  const settle = () => {
    frame = null;
    if (!element.isConnected || viewport.clientHeight === 0) return;
    frames += 1;
    const top = viewport.scrollTop;
    quiet = Math.abs(top - last) < 0.5 ? quiet + 1 : 0;
    last = top;
    if (quiet >= JUMP_QUIET_FRAMES) {
      const next = target();
      if (Math.abs(next - top) < 2) return;
      scrollTo(next, "auto");
      quiet = 0;
    }
    if (frames < JUMP_SETTLE_FRAMES) frame = requestAnimationFrame(settle);
  };
  const first = target();
  const plan = jumpPlan(first - viewport.scrollTop, viewport.clientHeight, reducedMotion);
  const behavior = plan.smooth ? "smooth" : "auto";
  if (plan.teleportBy === 0) {
    scrollTo(first, behavior);
    frame = requestAnimationFrame(settle);
  } else {
    scrollTo(viewport.scrollTop + plan.teleportBy, "auto");
    frame = requestAnimationFrame(() => {
      scrollTo(target(), behavior);
      frame = requestAnimationFrame(settle);
    });
  }
  return () => {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
  };
}

// ---------------------------------------------------------------------------
// Scroll anchoring fallback: the first visible row before a data commit keeps
// its offset after it, whatever the browser's own anchoring did. The row is
// kept mounted through the commit by the timeline (its reader anchor).

interface AnchorKeeperProps {
  viewportRef: RefObject<HTMLDivElement | null>;
  listRef: RefObject<HTMLOListElement | null>;
  stick: RefObject<StickState>;
  /** Changes with the data (and, windowed, the page bands); only commits that change it are corrected. */
  dataVersion: unknown;
  /** The viewport's scrollTop after a correction. */
  onCorrected(scrollTop: number): void;
  children: ReactNode;
}

export class AnchorKeeper extends Component<AnchorKeeperProps> {
  getSnapshotBeforeUpdate(previous: AnchorKeeperProps): RowOffset | null {
    if (previous.dataVersion === this.props.dataVersion || this.props.stick.current.pinned) return null;
    const viewport = this.props.viewportRef.current;
    const list = this.props.listRef.current;
    if (viewport === null || list === null || viewport.clientHeight === 0) return null;
    return firstVisibleRow(viewport, list);
  }

  componentDidUpdate(_previous: AnchorKeeperProps, _state: unknown, snapshot: RowOffset | null): void {
    if (snapshot === null) return;
    const viewport = this.props.viewportRef.current;
    const row = findRow(this.props.listRef.current, snapshot.anchor.row);
    if (viewport === null || row === null || !viewport.clientHeight || !viewport.scrollHeight) return;
    const delta = row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - snapshot.offset;
    if (Math.abs(delta) >= 0.5) viewport.scrollTop += delta;
    this.props.onCorrected(viewport.scrollTop);
  }

  render(): ReactNode {
    return this.props.children;
  }
}
