import { useEffect, useRef, type HTMLAttributes } from "react";

import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { mobileHaptic } from "./mobileHaptic";
import { LONG_PRESS_MS, movedPastSlop, startsLongPress } from "./longPressModel";

/**
 * A long press on a phone (`longPressModel.ts`): `onLongPress` runs once the finger has rested
 * `LONG_PRESS_MS`; moving it, lifting it, a scroll or a swipe cancels, and the click that ends a
 * long press is swallowed so it opens nothing. Icon buttons act on their own. One timer, cleared
 * on cancel and on unmount; nothing is returned while disabled or off a phone.
 */
export function useLongPress(onLongPress: () => void, enabled: boolean): HTMLAttributes<HTMLElement> {
  const pending = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number } | null>(null);
  const firedAt = useRef(0);
  const run = useRef(onLongPress);
  run.current = onLongPress;
  const active = enabled && isMobileRuntime();

  function cancel() {
    if (pending.current !== null) clearTimeout(pending.current.timer);
    pending.current = null;
  }
  useEffect(() => {
    if (!active) return;
    window.addEventListener("hub:mobile-swipe-start", cancel);
    window.addEventListener("scroll", cancel, true);
    return () => {
      window.removeEventListener("hub:mobile-swipe-start", cancel);
      window.removeEventListener("scroll", cancel, true);
      cancel();
    };
  }, [active]);

  function swallowAfterFire(event: { preventDefault(): void; stopPropagation(): void }) {
    if (firedAt.current !== 0 && performance.now() - firedAt.current < 800) {
      event.preventDefault();
      event.stopPropagation();
    }
  }

  if (!active) return {};
  return {
    onPointerDown: (event) => {
      cancel();
      if (!startsLongPress(event)) return;
      if (event.target instanceof Element && event.target.closest(".hub-icon-button") !== null) return;
      firedAt.current = 0;
      pending.current = {
        x: event.clientX,
        y: event.clientY,
        timer: setTimeout(() => {
          pending.current = null;
          firedAt.current = performance.now();
          mobileHaptic("longPress");
          run.current();
        }, LONG_PRESS_MS),
      };
    },
    onPointerMove: (event) => {
      const value = pending.current;
      if (value !== null && movedPastSlop(value, { x: event.clientX, y: event.clientY })) cancel();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onClickCapture: swallowAfterFire,
    // The system's own long-press menu would open the row's menu behind the selection.
    onContextMenuCapture: swallowAfterFire,
  };
}
