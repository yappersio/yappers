// A phone sheet's swipe-down dismiss (`HubDialog`'s `swipeToDismiss`): the header is the grip,
// like `useDialogDrag`'s window grip. The offset is written to `--hub-sheet-offset`, read by the
// content's `translate`, so a drag never commits React state. A short, fast flick closes as well
// as a long pull; anything less settles back.

import { useCallback, useRef, type PointerEvent, type RefObject } from "react";

/** Presses on these are the control's own, not the start of a sheet swipe. */
const OWN_PRESS =
  "button, a[href], input, select, textarea, [role='button'], [role='slider'], [data-no-drag]";

const DISMISS_DISTANCE = 96;
const FLICK_DISTANCE = 32;
const FLICK_VELOCITY = 0.65;

/** Whether a pull of `distance` px at `velocity` px/ms dismisses the sheet. */
export function sheetSwipeDismisses(distance: number, velocity: number): boolean {
  return distance > DISMISS_DISTANCE || (distance > FLICK_DISTANCE && velocity > FLICK_VELOCITY);
}

export interface SheetSwipeHandlers {
  onPointerDown(event: PointerEvent<HTMLElement>): void;
  onPointerMove(event: PointerEvent<HTMLElement>): void;
  onPointerUp(event: PointerEvent<HTMLElement>): void;
  onPointerCancel(event: PointerEvent<HTMLElement>): void;
}

interface Drag {
  pointerId: number;
  startY: number;
  lastY: number;
  time: number;
  velocity: number;
  distance: number;
}

export function useSheetSwipe(
  enabled: boolean,
  content: RefObject<HTMLElement | null>,
  onDismiss: () => void,
  locked: boolean,
): SheetSwipeHandlers {
  const drag = useRef<Drag | null>(null);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;
  const lockedRef = useRef(locked);
  lockedRef.current = locked;

  const place = useCallback(
    (offset: number) => {
      content.current?.style.setProperty("--hub-sheet-offset", `${offset}px`);
    },
    [content],
  );

  const onPointerDown = useCallback(
    (event: PointerEvent<HTMLElement>) => {
      if (!enabled || lockedRef.current || drag.current !== null || !event.isPrimary || event.button !== 0) return;
      if (event.target instanceof Element && event.target.closest(OWN_PRESS) !== null) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      content.current?.setAttribute("data-sheet-dragging", "");
      drag.current = {
        pointerId: event.pointerId,
        startY: event.clientY,
        lastY: event.clientY,
        time: event.timeStamp,
        velocity: 0,
        distance: 0,
      };
    },
    [enabled, content],
  );

  const onPointerMove = useCallback(
    (event: PointerEvent<HTMLElement>) => {
      const current = drag.current;
      if (current === null || current.pointerId !== event.pointerId) return;
      current.velocity = (event.clientY - current.lastY) / Math.max(1, event.timeStamp - current.time);
      current.lastY = event.clientY;
      current.time = event.timeStamp;
      current.distance = Math.max(0, event.clientY - current.startY);
      place(current.distance);
    },
    [place],
  );

  const finish = useCallback(
    (event: PointerEvent<HTMLElement>, cancelled: boolean) => {
      const current = drag.current;
      if (current === null || current.pointerId !== event.pointerId) return;
      drag.current = null;
      content.current?.removeAttribute("data-sheet-dragging");
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
      if (!cancelled && !lockedRef.current && sheetSwipeDismisses(current.distance, current.velocity)) {
        dismissRef.current();
        return;
      }
      place(0);
    },
    [content, place],
  );

  return {
    onPointerDown,
    onPointerMove,
    onPointerUp: (event) => finish(event, false),
    onPointerCancel: (event) => finish(event, true),
  };
}
