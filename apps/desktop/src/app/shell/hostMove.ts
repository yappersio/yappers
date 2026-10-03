// Moving a stable host element between places without losing what it holds
// (design-system 9.3: region and scene content never remounts). Used by the
// shell's region placeholders and by any view that parks a pre-rendered
// subtree (P3's Space scenes): capture before the host leaves its place,
// move it, restore after it arrives.

/** What a host holds that a move out of the document would lose. */
export interface HostState {
  focus: HTMLElement | null;
  scrolls: readonly (readonly [Element, number, number])[];
}

/** The offsets an element reported the last time it scrolled. */
interface ScrollRecord {
  top: number;
  left: number;
}

// Every element that is scrolled off its origin. Weakly held: a scene that is gone for good must not
// stay in memory because it once scrolled.
const records = new WeakMap<Element, ScrollRecord>();
const handles = new WeakMap<Element, WeakRef<Element>>();
const scrolled = new Set<WeakRef<Element>>();

function recordScroll(event: Event): void {
  const target = event.target as Partial<Element> | null;
  // The document itself scrolls too; only elements are kept. Inside a scroll event layout is clean, so
  // these reads cost nothing.
  if (target === null || target.nodeType !== 1) return;
  const element = target as Element;
  const { scrollTop: top, scrollLeft: left } = element;
  const handle = handles.get(element);
  if (top === 0 && left === 0) {
    records.delete(element);
    if (handle !== undefined) {
      scrolled.delete(handle);
      handles.delete(element);
    }
    return;
  }
  records.set(element, { top, left });
  if (handle === undefined) {
    const created = new WeakRef(element);
    handles.set(element, created);
    scrolled.add(created);
  } else {
    // Capture may have pruned this handle while the same element was detached.
    scrolled.add(handle);
  }
}

/**
 * Records the offsets of whatever scrolls, from its scroll events: a scroll
 * event does not bubble, but the capture phase sees it at the document. Parking
 * a host then reads no layout: a `scrollTop` read in a commit that has already
 * touched the document forces the whole document's style and layout early, and
 * again after the commit (reading it on every element of a scene cost 218 ms
 * of one warm Space trip, docs/design/perf/).
 */
export function trackScrolling(target: Pick<Document, "addEventListener">): void {
  target.addEventListener("scroll", recordScroll, { capture: true, passive: true });
}

if (typeof document !== "undefined") trackScrolling(document);

/** Records the focused element and the offsets of the scrolled elements inside `host`. It reads no layout. */
export function captureHostState(host: HTMLElement): HostState {
  const active = host.ownerDocument.activeElement;
  const scrolls: Array<readonly [Element, number, number]> = [];
  for (const handle of scrolled) {
    const element = handle.deref();
    const record = element === undefined ? undefined : records.get(element);
    if (element === undefined || record === undefined || !element.isConnected) {
      scrolled.delete(handle);
      continue;
    }
    if (host.contains(element)) scrolls.push([element, record.top, record.left]);
  }
  return { focus: active instanceof HTMLElement && host.contains(active) ? active : null, scrolls };
}

/** Puts back what `captureHostState` recorded (elements that left the host are skipped). */
export function restoreHostState(state: HostState): void {
  for (const [element, top, left] of state.scrolls) {
    if (!element.isConnected) continue;
    element.scrollTop = top;
    element.scrollLeft = left;
  }
  const focus = state.focus;
  if (focus !== null && focus.isConnected && focus.ownerDocument.activeElement !== focus) {
    focus.focus({ preventScroll: true });
  }
}

/**
 * Moves `host` into `parent`, with `Element.moveBefore` between two
 * connected places (it keeps focus and running animations), else by an
 * insertion. Scroll offsets are lost either way: the caller restores them.
 */
export function moveHost(parent: HTMLElement, host: HTMLElement): void {
  const move = (parent as HTMLElement & { moveBefore?: (node: Node, child: Node | null) => void }).moveBefore;
  if (typeof move === "function" && parent.isConnected && host.isConnected) {
    try {
      move.call(parent, host, null);
      return;
    } catch {
      // A move across documents or roots: fall back to an insertion.
    }
  }
  parent.append(host);
}
