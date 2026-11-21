import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent, type PointerEvent } from "react";
import { layerStack, useLayer } from "../shared/ui/overlay/layerStack";
import { mobileDrawerOpeningPoint } from "./nativeMetrics";
import { settleMobileSpring } from "./mobileSpring";

export type MobileDrawerSide = "left" | "right";
type Drag = {
  id: number; x: number; y: number; lastX: number; time: number; velocity: number;
  side: MobileDrawerSide | null; width: number; start: number; offset: number; captured: boolean;
};

/** Coordinates and animation writes stay out of React; state changes only when a gesture settles. */
export function useMobileDrawer(enabled = true) {
  const [side, setSide] = useState<MobileDrawerSide | null>(null);
  const leftRef = useRef<HTMLDivElement | null>(null);
  const rightRef = useRef<HTMLDivElement | null>(null);
  const scrimRef = useRef<HTMLDivElement | null>(null);
  const drag = useRef<Drag | null>(null);
  const frame = useRef(0);
  const suppressClick = useRef(false);
  const positions = useRef({ left: 0, right: 0 });
  const settling = useRef<Partial<Record<MobileDrawerSide, { stop(): void }>>>({});
  const release = useRef<{ side: MobileDrawerSide; velocity: number } | null>(null);
  const element = (which: MobileDrawerSide) => which === "left" ? leftRef.current : rightRef.current;

  function paint(which: MobileDrawerSide, offset: number, width: number, moving: boolean) {
    const target = element(which);
    if (!target) return;
    positions.current[which] = offset;
    target.dataset.dragging = moving ? "true" : "false";
    // While the release settles, the drawer stays exposed even at a momentary zero: only the
    // settle's own completion hides it, so the content never blinks out and back.
    target.dataset.exposed = moving || target.dataset.settling === "true" || offset > 0 ? "true" : "false";
    target.style.transform = `translate3d(${(which === "left" ? 1 : -1) * (offset - width)}px,0,0)`;
    if (scrimRef.current) {
      scrimRef.current.dataset.dragging = moving ? "true" : "false";
      const leftWidth = leftRef.current?.getBoundingClientRect().width ?? width;
      const rightWidth = rightRef.current?.getBoundingClientRect().width ?? width;
      scrimRef.current.style.opacity = String(Math.max(0, Math.min(1,
        Math.max(positions.current.left / Math.max(1, leftWidth), positions.current.right / Math.max(1, rightWidth)))));
    }
  }

  function settle(which: MobileDrawerSide, open: boolean, velocity = 0) {
    const target = element(which);
    if (!target) return;
    settling.current[which]?.stop();
    const width = target.getBoundingClientRect().width;
    target.dataset.settling = "true";
    if (scrimRef.current) scrimRef.current.dataset.settling = "true";
    settling.current[which] = settleMobileSpring(positions.current[which], open ? width : 0, velocity,
      offset => paint(which, offset, width, false), () => {
        target.dataset.settling = "false";
        if (!open) target.dataset.exposed = "false";
        if (leftRef.current?.dataset.settling !== "true" && rightRef.current?.dataset.settling !== "true" && scrimRef.current) scrimRef.current.dataset.settling = "false";
      });
  }

  const layer = useLayer(side !== null, {
    // The scrim belongs to this modal too. Marking just the drawer as live made
    // the shared in-page layer owner inert its sibling scrim, swallowing taps.
    kind: "sheet", modal: true, element: () => side ? element(side)?.parentElement ?? null : null,
    onDismiss: () => setSide(null), returnFocus: true, dismissOnOutsidePress: false,
  });
  useLayoutEffect(() => {
    for (const which of ["left", "right"] as const) settle(which, which === side, release.current?.side === which ? release.current.velocity : 0);
    release.current = null;
    if (side) {
      const searchTitle = side === "right" ? element(side)?.querySelector<HTMLElement>('[data-scope="space-search"][data-part="title"]') : null;
      (searchTitle ?? element(side)?.querySelector<HTMLElement>('button,a[href],[tabindex="0"]'))?.focus({ preventScroll: true });
    }
  }, [side]);
  useEffect(() => () => {
    if (frame.current) cancelAnimationFrame(frame.current);
    settling.current.left?.stop(); settling.current.right?.stop();
  }, []);

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.isPrimary) suppressClick.current = false;
    if ((!enabled && side===null) || event.pointerType === "mouse" || !event.isPrimary) return;
    if(side===null&&!mobileDrawerOpeningPoint(event.clientX,event.clientY))return;
    const top = layerStack.top();
    if (top !== null && top.id !== layer.current?.id && top.kind !== "tooltip" && top.kind !== "hover-card") return;
    const target = event.target as Element;
    if (target.closest('input,textarea,select,[role="slider"],[data-mobile-sheet],[data-mobile-gesture="local"]')) return;
    if (window.getSelection()?.toString()) return;
    const width = (side ? element(side) : leftRef.current)?.getBoundingClientRect().width ?? 0;
    drag.current = { id: event.pointerId, x: event.clientX, y: event.clientY, lastX: event.clientX,
      time: event.timeStamp, velocity: 0, side: side ?? (event.clientX < window.innerWidth / 2 ? "left" : "right"),
      width, start: side ? width : 0, offset: side ? width : 0, captured: false };
  }

  function onPointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    const dx = event.clientX - current.x;
    const dy = event.clientY - current.y;
    if (!current.captured) {
      if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) { drag.current = null; return; }
      if (Math.abs(dx) < 10 || Math.abs(dx) <= Math.abs(dy)) return;
      if (!current.side) return;
      // A closed drawer belongs to the touched edge; an outward flick cannot open the other side.
      if (current.start === 0 && dx * (current.side === "left" ? 1 : -1) <= 0) { drag.current = null; return; }
      const target = element(current.side);
      if (!target) return;
      current.width = target.getBoundingClientRect().width;
      if (current.width === 0) return;
      settling.current.left?.stop(); settling.current.right?.stop();
      if (leftRef.current) leftRef.current.dataset.settling = "false";
      if (rightRef.current) rightRef.current.dataset.settling = "false";
      if (scrimRef.current) scrimRef.current.dataset.settling = "false";
      target.dataset.settling = "false";
      const other = current.side === "left" ? "right" : "left";
      const otherTarget = element(other);
      if (otherTarget) paint(other, 0, otherTarget.getBoundingClientRect().width, false);
      current.start = positions.current[current.side];
      current.captured = true;
      window.dispatchEvent(new Event("hub:mobile-swipe-start"));
      event.currentTarget.setPointerCapture(event.pointerId);
    }
    const elapsed = Math.max(1, event.timeStamp - current.time);
    current.velocity = (event.clientX - current.lastX) / elapsed;
    current.lastX = event.clientX;
    current.time = event.timeStamp;
    const direction = current.side === "left" ? 1 : -1;
    const distance = current.start + dx * direction;
    // Overshoot has resistance and springs back on release.
    current.offset = distance < 0 ? -Math.sqrt(-distance) * 2 : distance > current.width
      ? current.width + Math.sqrt(distance - current.width) * 2 : distance;
    event.preventDefault();
    if (!frame.current) frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      const latest = drag.current;
      if (latest?.side) paint(latest.side, latest.offset, latest.width, true);
    });
  }

  function finish(event: PointerEvent<HTMLDivElement>, cancelled: boolean) {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    drag.current = null;
    if (frame.current) { cancelAnimationFrame(frame.current); frame.current = 0; }
    if (!current.side || !current.captured) return;
    suppressClick.current = true;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
    const direction = current.side === "left" ? 1 : -1;
    const elapsed = event.timeStamp - current.time;
    if (!cancelled) {
      // Native/WebView delivery can skip the final MOVE; UP still carries the actual endpoint.
      const finalDelta = event.clientX - current.lastX;
      if (Math.abs(finalDelta) > .5 && elapsed > 0 && elapsed <= 100) current.velocity = finalDelta / elapsed;
      const distance = current.start + (event.clientX - current.x) * direction;
      current.offset = distance < 0 ? -Math.sqrt(-distance) * 2 : distance > current.width
        ? current.width + Math.sqrt(distance - current.width) * 2 : distance;
      paint(current.side, current.offset, current.width, false);
    }
    const velocity = elapsed >= 0 && elapsed <= 100 ? current.velocity * direction : 0;
    const open = cancelled ? side === current.side : Math.abs(velocity) > 0.45
      ? velocity > 0 : current.offset > current.width * (current.start > 0 ? 0.6 : 0.4);
    const nextSide = open ? current.side : null;
    if (nextSide === side) settle(current.side, open, velocity);
    else { release.current = { side: current.side, velocity }; setSide(nextSide); }
  }

  return { side, setSide, leftRef, rightRef, scrimRef, gestureProps: {
    onPointerDown, onPointerMove,
    onClickCapture: (event: MouseEvent<HTMLDivElement>) => {
      if (suppressClick.current && event.isTrusted) { suppressClick.current = false; event.preventDefault(); event.stopPropagation(); }
    },
    onPointerUp: (event: PointerEvent<HTMLDivElement>) => finish(event, false),
    onPointerCancel: (event: PointerEvent<HTMLDivElement>) => finish(event, true),
  } };
}
