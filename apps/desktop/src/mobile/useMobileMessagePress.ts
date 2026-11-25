import { useEffect, useRef, type HTMLAttributes } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { mobileHaptic } from "./mobileHaptic";

/** Long press reuses the owner's context-menu action list; scrolling and interactive children win. */
export function useMobileMessagePress(enabled: boolean, allowInteractiveRoot = false): HTMLAttributes<HTMLElement> {
  const pending = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number; target: HTMLElement } | null>(null);
  const lastOpened = useRef(0);
  function cancel() {
    if (pending.current !== null) {
      clearTimeout(pending.current.timer);
      pending.current.target.removeAttribute("data-mobile-pressed");
    }
    pending.current = null;
  }
  useEffect(() => cancel, []);
  useEffect(() => {
    if (!enabled || !isMobileRuntime()) return;
    window.addEventListener("hub:mobile-swipe-start", cancel);
    window.addEventListener("scroll", cancel, true);
    return () => {
      window.removeEventListener("hub:mobile-swipe-start", cancel);
      window.removeEventListener("scroll", cancel, true);
      cancel();
    };
  }, [enabled]);
  useEffect(() => { if (!enabled) cancel(); }, [enabled]);
  if (!enabled || !isMobileRuntime()) return {};
  return {
    onPointerDown: (event) => {
      cancel();
      if (!event.isPrimary || event.pointerType === "mouse" || event.button !== 0) return;
      if (event.target instanceof Element) {
        const interactive = event.target.closest('button, a, input, textarea, [role="button"], [role="slider"]');
        if (interactive && (!allowInteractiveRoot || interactive !== event.currentTarget)) return;
      }
      lastOpened.current = 0;
      const target = event.currentTarget;
      const x = event.clientX;
      const y = event.clientY;
      target.setAttribute("data-mobile-pressed", "");
      pending.current = { x, y, target, timer: setTimeout(() => {
        cancel();
        if (!target.isConnected) return;
        const selection = window.getSelection();
        if (selection !== null && (selection.isCollapsed || selection.toString().length === 0)) {
          selection.removeAllRanges();
        }
        mobileHaptic("longPress");
        target.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: x, clientY: y }));
        lastOpened.current = performance.now();
      }, 350) };
    },
    onPointerMove: (event) => { const value = pending.current; if (value && Math.hypot(event.clientX - value.x, event.clientY - value.y) > 10) cancel(); },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenuCapture: (event) => { cancel(); if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
    onClickCapture: (event) => { if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
  };
}
