// The grip of a draggable dialog (`HubDialog`'s `draggable`): pressing the
// header and moving the pointer carries the window, limited so a strip of the
// header stays on screen (`dialogDragModel.ts`). The offset lives in two
// custom properties on the dialog's content (`--hub-dialog-x` and
// `--hub-dialog-y`, read by its `translate`), written straight to the element
// while the pointer moves, so a drag never commits React state and moves only
// a compositor layer. Double-clicking the header puts the window back.

import {
  useCallback,
  useEffect,
  useRef,
  type MouseEvent,
  type PointerEvent,
  type RefObject,
} from "react";

import { promoteForGesture } from "../motion/promote";
import { clampDragDelta, type Box, type Offset } from "./dialogDragModel";

/** Presses on these are the control's own, not the start of a drag. */
const OWN_PRESS =
  "button, a[href], input, select, textarea, [role='button'], [role='slider'], [data-no-drag]";

interface Drag {
  pointerId: number;
  origin: Offset;
  base: Offset;
  start: Box;
  release: () => void;
}

export interface DialogDragHandlers {
  onPointerDown(event: PointerEvent<HTMLElement>): void;
  onPointerMove(event: PointerEvent<HTMLElement>): void;
  onPointerUp(event: PointerEvent<HTMLElement>): void;
  onPointerCancel(event: PointerEvent<HTMLElement>): void;
  onDoubleClick(event: MouseEvent<HTMLElement>): void;
}

export function useDialogDrag(
  enabled: boolean,
  content: RefObject<HTMLElement | null>,
): DialogDragHandlers {
  const offset = useRef<Offset>({ x: 0, y: 0 });
  const drag = useRef<Drag | null>(null);

  const place = useCallback(
    (next: Offset) => {
      offset.current = next;
      content.current?.style.setProperty("--hub-dialog-x", `${next.x}px`);
      content.current?.style.setProperty("--hub-dialog-y", `${next.y}px`);
    },
    [content],
  );

  // A window taken to the edge stays reachable when the viewport shrinks.
  useEffect(() => {
    if (!enabled) return undefined;
    const onResize = () => {
      const element = content.current;
      if (element === null || (offset.current.x === 0 && offset.current.y === 0)) return;
      const box = element.getBoundingClientRect();
      const start: Box = {
        left: box.left - offset.current.x,
        top: box.top - offset.current.y,
        width: box.width,
        height: box.height,
      };
      const viewport = { width: window.innerWidth, height: window.innerHeight };
      const kept = clampDragDelta(start, offset.current, viewport);
      if (kept.x !== offset.current.x || kept.y !== offset.current.y) place(kept);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [content, enabled, place]);

  const onPointerDown = useCallback(
    (event: PointerEvent<HTMLElement>) => {
      const element = content.current;
      if (!enabled || element === null || drag.current !== null || event.button !== 0) return;
      if (event.target instanceof Element && event.target.closest(OWN_PRESS) !== null) return;
      const box = element.getBoundingClientRect();
      event.currentTarget.setPointerCapture(event.pointerId);
      event.currentTarget.setAttribute("data-dragging", "");
      drag.current = {
        pointerId: event.pointerId,
        origin: { x: event.clientX, y: event.clientY },
        base: offset.current,
        start: { left: box.left, top: box.top, width: box.width, height: box.height },
        release: promoteForGesture(element),
      };
    },
    [content, enabled],
  );

  const onPointerMove = useCallback(
    (event: PointerEvent<HTMLElement>) => {
      const current = drag.current;
      if (current === null || current.pointerId !== event.pointerId) return;
      const moved = clampDragDelta(
        current.start,
        { x: event.clientX - current.origin.x, y: event.clientY - current.origin.y },
        { width: window.innerWidth, height: window.innerHeight },
      );
      place({ x: current.base.x + moved.x, y: current.base.y + moved.y });
    },
    [place],
  );

  const end = useCallback((event: PointerEvent<HTMLElement>) => {
    const current = drag.current;
    if (current === null || current.pointerId !== event.pointerId) return;
    drag.current = null;
    current.release();
    event.currentTarget.removeAttribute("data-dragging");
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  }, []);

  const onDoubleClick = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      if (event.target instanceof Element && event.target.closest(OWN_PRESS) !== null) return;
      place({ x: 0, y: 0 });
    },
    [place],
  );

  return { onPointerDown, onPointerMove, onPointerUp: end, onPointerCancel: end, onDoubleClick };
}
