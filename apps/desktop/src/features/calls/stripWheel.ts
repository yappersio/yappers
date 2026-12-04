// A strip that scrolls sideways (the voice-only two-row strip over the chat, the row of other
// cameras under a focused picture) must answer a mouse's wheel: a wheel only turns vertically, so
// without this the cut tile at the edge is reachable by shift-wheel or a trackpad alone.

import { useEffect } from "react";

/** The scroll box's measures the wheel decision reads. */
export interface StripScrollBox {
  scrollWidth: number;
  clientWidth: number;
  scrollHeight: number;
  clientHeight: number;
  scrollLeft: number;
}

/**
 * The sideways distance a wheel turn moves the strip, or `null` when the browser should keep it:
 * the strip has no sideways overflow or does scroll vertically (the column beside a picture), the
 * turn is already sideways (a trackpad), carries a zoom modifier, or the strip is at the edge the
 * turn points to (the page's own scroll then continues).
 */
export function stripWheelDelta(
  box: StripScrollBox,
  wheel: { deltaX: number; deltaY: number; ctrlKey: boolean },
): number | null {
  if (wheel.ctrlKey || wheel.deltaY === 0 || Math.abs(wheel.deltaX) >= Math.abs(wheel.deltaY)) {
    return null;
  }
  if (box.scrollWidth <= box.clientWidth + 1 || box.scrollHeight > box.clientHeight + 1) return null;
  const maxLeft = box.scrollWidth - box.clientWidth;
  if (wheel.deltaY < 0 && box.scrollLeft <= 0) return null;
  if (wheel.deltaY > 0 && box.scrollLeft >= maxLeft - 1) return null;
  return wheel.deltaY;
}

/** Turns a mouse wheel over `node` into sideways scrolling where `stripWheelDelta` says so. */
export function useStripWheel(node: HTMLElement | null): void {
  useEffect(() => {
    if (node === null) return undefined;
    const onWheel = (event: WheelEvent) => {
      const delta = stripWheelDelta(node, event);
      if (delta === null) return;
      event.preventDefault();
      node.scrollLeft += delta;
    };
    // Not passive: the wheel's default (scrolling an ancestor) is what this replaces.
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => node.removeEventListener("wheel", onWheel);
  }, [node]);
}
