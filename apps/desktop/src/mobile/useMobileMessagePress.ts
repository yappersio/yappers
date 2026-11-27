import { useEffect, useRef, type HTMLAttributes } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { mobileHaptic } from "./mobileHaptic";
import {
  armPendingPress,
  cancelPendingPress,
  holdPageCancelListeners,
  pendingPressOwner,
  pendingPressPoint,
  releasePageCancelListeners,
} from "./pendingPress";

/** Long press reuses the owner's context-menu action list; scrolling and interactive children win. */
export function useMobileMessagePress(enabled: boolean, allowInteractiveRoot = false): HTMLAttributes<HTMLElement> {
  const owner = useRef<object>({});
  const lastOpened = useRef(0);
  function cancel() {
    cancelPendingPress(owner.current);
  }
  useEffect(() => cancel, []);
  useEffect(() => {
    if (!enabled || !isMobileRuntime()) return;
    holdPageCancelListeners();
    return () => {
      cancel();
      releasePageCancelListeners();
    };
    // `cancel` reads the stable owner token.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled]);
  useEffect(() => { if (!enabled) cancel(); }, [enabled]);
  if (!enabled || !isMobileRuntime()) return {};
  return {
    onPointerDown: (event) => {
      cancelPendingPress();
      if (!event.isPrimary || event.pointerType === "mouse" || event.button !== 0) return;
      if (event.target instanceof Element) {
        const interactive = event.target.closest('button, a, input, textarea, [role="button"], [role="slider"]');
        if (interactive && (!allowInteractiveRoot || interactive !== event.currentTarget)) return;
      }
      lastOpened.current = 0;
      const target = event.currentTarget;
      const ownerToken = owner.current;
      const x = event.clientX;
      const y = event.clientY;
      target.setAttribute("data-mobile-pressed", "");
      const timer = setTimeout(() => {
        if (pendingPressOwner() !== ownerToken) return;
        cancelPendingPress();
        if (!target.isConnected) return;
        const selection = window.getSelection();
        if (selection !== null && (selection.isCollapsed || selection.toString().length === 0)) {
          selection.removeAllRanges();
        }
        mobileHaptic("longPress");
        target.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: x, clientY: y }));
        lastOpened.current = performance.now();
      }, 350);
      armPendingPress(ownerToken, { x, y }, timer, () => target.removeAttribute("data-mobile-pressed"));
    },
    onPointerMove: (event) => {
      const point = pendingPressPoint(owner.current);
      if (point !== null &&
        Math.hypot(event.clientX - point.x, event.clientY - point.y) > 10) cancelPendingPress();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenuCapture: (event) => { cancel(); if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
    onClickCapture: (event) => { if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
  };
}
