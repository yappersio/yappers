import { useEffect, useRef, type HTMLAttributes } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";

/** Long press reuses the owner's context-menu action list; scrolling and interactive children win. */
export function useMobileMessagePress(enabled: boolean): HTMLAttributes<HTMLElement> {
  const pending = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number } | null>(null);
  const lastOpened = useRef(0);
  function cancel() { if (pending.current !== null) clearTimeout(pending.current.timer); pending.current = null; }
  useEffect(() => cancel, []);
  useEffect(() => {
    if (!enabled || !isMobileRuntime()) return;
    window.addEventListener("hub:mobile-swipe-start", cancel);
    return () => window.removeEventListener("hub:mobile-swipe-start", cancel);
  }, [enabled]);
  useEffect(() => { if (!enabled) cancel(); }, [enabled]);
  if (!enabled || !isMobileRuntime()) return {};
  return {
    onPointerDown: (event) => {
      cancel();
      if (!event.isPrimary || event.pointerType === "mouse" || event.button !== 0) return;
      if (event.target instanceof Element && event.target.closest('button, a, input, textarea, [role="button"], [role="slider"]')) return;
      lastOpened.current = 0;
      const target = event.currentTarget;
      const x = event.clientX;
      const y = event.clientY;
      pending.current = { x, y, timer: setTimeout(() => {
        cancel();
        if (!target.isConnected) return;
        window.getSelection()?.removeAllRanges();
        target.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: x, clientY: y }));
        lastOpened.current = performance.now();
      }, 320) };
    },
    onPointerMove: (event) => { const value = pending.current; if (value && Math.hypot(event.clientX - value.x, event.clientY - value.y) > 10) cancel(); },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenuCapture: (event) => { cancel(); if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
    onClickCapture: (event) => { if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
  };
}
