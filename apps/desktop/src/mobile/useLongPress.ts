import { useEffect, useRef, type HTMLAttributes } from "react";

import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { mobileHaptic } from "./mobileHaptic";
import { LONG_PRESS_MS, movedPastSlop, startsLongPress } from "./longPressModel";
import {
  armPendingPress,
  cancelPendingPress,
  holdPageCancelListeners,
  pendingPressOwner,
  pendingPressPoint,
  releasePageCancelListeners,
} from "./pendingPress";

/**
 * A long press on a phone (`longPressModel.ts`): `onLongPress` runs once the finger has rested
 * `LONG_PRESS_MS`; moving it, lifting it, a scroll or a swipe cancels, and the click that ends a
 * long press is swallowed so it opens nothing. Icon buttons act on their own. One timer, shared
 * page listeners, and nothing left on cancel or unmount; nothing is returned while disabled or
 * off a phone.
 */
export function useLongPress(onLongPress: () => void, enabled: boolean): HTMLAttributes<HTMLElement> {
  const owner = useRef<object>({});
  const firedAt = useRef(0);
  const run = useRef(onLongPress);
  run.current = onLongPress;
  const active = enabled && isMobileRuntime();

  function cancel() {
    cancelPendingPress(owner.current);
  }
  useEffect(() => {
    if (!active) return;
    holdPageCancelListeners();
    return () => {
      cancel();
      releasePageCancelListeners();
    };
    // `cancel` reads the stable owner token.
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
      cancelPendingPress();
      if (!startsLongPress(event)) return;
      if (event.target instanceof Element && event.target.closest(".hub-icon-button") !== null) return;
      firedAt.current = 0;
      const token = owner.current;
      const timer = setTimeout(() => {
        if (pendingPressOwner() !== token) return;
        cancelPendingPress(token);
        firedAt.current = performance.now();
        mobileHaptic("longPress");
        run.current();
      }, LONG_PRESS_MS);
      armPendingPress(token, { x: event.clientX, y: event.clientY }, timer, () => undefined);
    },
    onPointerMove: (event) => {
      const point = pendingPressPoint(owner.current);
      if (point !== null && movedPastSlop(point, { x: event.clientX, y: event.clientY })) cancel();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onClickCapture: swallowAfterFire,
    // The system's own long-press menu would open the row's menu behind the selection.
    onContextMenuCapture: swallowAfterFire,
  };
}
