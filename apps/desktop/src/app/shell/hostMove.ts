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

/** Records the focused element and every scrolled descendant's offsets inside `host`. */
export function captureHostState(host: HTMLElement): HostState {
  const active = host.ownerDocument.activeElement;
  const scrolls = [...host.querySelectorAll("*")]
    .filter((element) => element.scrollTop !== 0 || element.scrollLeft !== 0)
    .map((element) => [element, element.scrollTop, element.scrollLeft] as const);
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
