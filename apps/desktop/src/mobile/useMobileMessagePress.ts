import { useEffect, useRef, type HTMLAttributes } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { mobileHaptic } from "./mobileHaptic";

interface PendingPress {
  timer: ReturnType<typeof setTimeout>;
  x: number;
  y: number;
  target: HTMLElement;
  owner: object;
}

/** The one press waiting to become a long press; a row unmounts with nothing else to clean. */
let pendingPress: PendingPress | null = null;
/** How many rows share the page's two cancel listeners. */
let listenerUsers = 0;

function cancelPendingPress(): void {
  const press = pendingPress;
  if (press === null) return;
  pendingPress = null;
  clearTimeout(press.timer);
  press.target.removeAttribute("data-mobile-pressed");
}

function cancelFromPage(): void {
  cancelPendingPress();
}

/** One scroll and one swipe listener for every row, added with the first enabled row. */
function holdPageCancelListeners(): void {
  listenerUsers += 1;
  if (listenerUsers > 1) return;
  window.addEventListener("hub:mobile-swipe-start", cancelFromPage);
  window.addEventListener("scroll", cancelFromPage, true);
}

function releasePageCancelListeners(): void {
  if (listenerUsers === 0) return;
  listenerUsers -= 1;
  if (listenerUsers > 0) return;
  window.removeEventListener("hub:mobile-swipe-start", cancelFromPage);
  window.removeEventListener("scroll", cancelFromPage, true);
  cancelPendingPress();
}

/** Long press reuses the owner's context-menu action list; scrolling and interactive children win. */
export function useMobileMessagePress(enabled: boolean, allowInteractiveRoot = false): HTMLAttributes<HTMLElement> {
  const owner = useRef<object>({});
  const lastOpened = useRef(0);
  function cancel() {
    if (pendingPress?.owner === owner.current) cancelPendingPress();
  }
  useEffect(() => cancel, []);
  useEffect(() => {
    if (!enabled || !isMobileRuntime()) return;
    holdPageCancelListeners();
    return () => {
      cancel();
      releasePageCancelListeners();
    };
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
      pendingPress = { x, y, target, owner: ownerToken, timer: setTimeout(() => {
        if (pendingPress?.owner !== ownerToken) return;
        cancelPendingPress();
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
    onPointerMove: (event) => {
      const value = pendingPress;
      if (value !== null && value.owner === owner.current &&
        Math.hypot(event.clientX - value.x, event.clientY - value.y) > 10) cancelPendingPress();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenuCapture: (event) => { cancel(); if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
    onClickCapture: (event) => { if (performance.now() - lastOpened.current < 800 && lastOpened.current !== 0) { event.preventDefault(); event.stopPropagation(); } },
  };
}
