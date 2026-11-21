// Floating positioning (design-system 7.3): one wrapper over floating-ui for
// every floating kind, with `strategy: "fixed"`, `autoUpdate`, the
// root-zoom-aware platform, `data-side` / `data-align` from the resolved
// placement, and `--hub-transform-origin`, `--hub-anchor-width`,
// `--hub-available-width` and `--hub-available-height` written through CSSOM
// (CSP-safe). Surfaces stay `visibility: hidden` until positioned
// (`data-positioned`), and enter and leave through `data-status` (initial,
// open, close) so the CSS transitions run on the compositor.

import {
  arrow as arrowMiddleware,
  autoUpdate,
  flip,
  hide,
  offset,
  shift,
  size,
  useFloating,
  type Middleware,
  type OpenChangeReason,
  type Placement,
  type UseFloatingReturn,
} from "@floating-ui/react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
} from "react";

import { boxFlip, easingCurve, bottomAnchored, endAnchored, morphOpacity } from "../motion/morphOrigin";
import { contentLayers } from "../motion/contentLayers";
import { curveKeyframes, sampleCurve } from "../motion/sampleCurve";
import { hubFloatingPlatform } from "./floatingPlatform";

export type FloatingKind =
  | "tooltip"
  | "popover"
  | "hover-card"
  | "menu"
  | "submenu"
  | "context-menu"
  | "select"
  | "combobox";

export type FloatingSide = "top" | "right" | "bottom" | "left";
export type FloatingAlign = "start" | "center" | "end";
export type OverlayStatus = "initial" | "open" | "close";

/** Viewport padding for flip and shift. */
const EDGE = 8;

const DEFAULT_PLACEMENT: Record<FloatingKind, Placement> = {
  tooltip: "top",
  popover: "bottom-end",
  "hover-card": "bottom-start",
  menu: "bottom-start",
  submenu: "right-start",
  "context-menu": "bottom-start",
  select: "bottom-start",
  combobox: "bottom-start",
};

/** Kinds that close when an ancestor of their anchor scrolls. */
const CLOSE_ON_ANCESTOR_SCROLL: ReadonlySet<FloatingKind> = new Set([
  "tooltip",
  "menu",
  "submenu",
  "context-menu",
  "select",
  "combobox",
]);

export interface HubFloatingOptions {
  open: boolean;
  onOpenChange(open: boolean, event?: Event, reason?: OpenChangeReason): void;
  /** Overrides the kind's placement. */
  placement?: Placement;
  /** The floating-ui tree node (menus and submenus). */
  nodeId?: string;
  /** `"match"`: exactly the anchor's width (select's `width="match"`); else at least it (select, combobox). */
  width?: "match";
  /** The arrow element of tooltips and popovers, when the skin draws one. */
  arrow?: RefObject<HTMLElement | SVGSVGElement | null>;
  /**
   * The element whose ancestors' scrolling closes the surface, when it is
   * positioned at a point (a context menu); by default its reference.
   */
  scrollAnchor?: { current: Element | null };
}

export interface HubFloating extends UseFloatingReturn {
  side: FloatingSide;
  align: FloatingAlign;
  /** Spread on the positioner: ref, fixed position, and the placement and readiness hooks. */
  positionerProps: {
    ref: (node: HTMLElement | null) => void;
    style: CSSProperties;
    "data-side": FloatingSide;
    "data-align": FloatingAlign;
    "data-positioned"?: "";
    "data-anchor-hidden"?: "";
  };
  /** Whether the surface is in the DOM (open, or playing its exit). */
  mounted: boolean;
  status: OverlayStatus;
}

function middlewareFor(kind: FloatingKind, options: HubFloatingOptions): Middleware[] {
  const writeSize = size({
    padding: EDGE,
    apply({ availableWidth, availableHeight, rects, elements }) {
      const style = elements.floating.style;
      style.setProperty("--hub-anchor-width", `${rects.reference.width}px`);
      style.setProperty("--hub-available-width", `${Math.max(0, availableWidth)}px`);
      style.setProperty("--hub-available-height", `${Math.max(0, availableHeight)}px`);
    },
  });
  const arrow = options.arrow === undefined ? [] : [arrowMiddleware({ element: options.arrow, padding: EDGE })];
  switch (kind) {
    case "tooltip":
      return [offset(8), flip({ padding: EDGE }), shift({ padding: EDGE }), ...arrow];
    case "popover":
      return [offset(8), flip({ padding: EDGE }), shift({ padding: EDGE }), writeSize, hide(), ...arrow];
    case "hover-card":
      return [offset(8), flip({ padding: EDGE }), shift({ padding: EDGE }), writeSize];
    case "menu":
      return [offset(6), flip({ padding: EDGE }), shift({ padding: EDGE }), writeSize];
    case "submenu":
      return [
        offset({ mainAxis: 0, crossAxis: -4 }),
        flip({ padding: EDGE, fallbackPlacements: ["left-start"] }),
        shift({ padding: EDGE }),
        writeSize,
      ];
    case "context-menu":
      return [offset(2), flip({ padding: EDGE }), shift({ padding: EDGE }), writeSize];
    case "select":
    case "combobox":
      return [offset(6), flip({ padding: EDGE }), shift({ padding: EDGE }), writeSize];
  }
}

function sideAndAlign(placement: Placement): { side: FloatingSide; align: FloatingAlign } {
  const [side, align] = placement.split("-") as [FloatingSide, "start" | "end" | undefined];
  return { side, align: align ?? "center" };
}

/** The transform origin that makes a surface grow out of its anchor. */
export function transformOrigin(side: FloatingSide, align: FloatingAlign): string {
  const cross = align === "start" ? "0%" : align === "end" ? "100%" : "50%";
  switch (side) {
    case "top":
      return `${cross} 100%`;
    case "bottom":
      return `${cross} 0%`;
    case "left":
      return `100% ${cross}`;
    case "right":
      return `0% ${cross}`;
  }
}

export function useHubFloating(kind: FloatingKind, options: HubFloatingOptions): HubFloating {
  const onOpenChangeRef = useRef(options.onOpenChange);
  onOpenChangeRef.current = options.onOpenChange;
  const scrollAnchorRef = useRef(options.scrollAnchor);
  scrollAnchorRef.current = options.scrollAnchor;
  const floating = useFloating({
    open: options.open,
    onOpenChange: (open, event, reason) => onOpenChangeRef.current(open, event, reason),
    nodeId: options.nodeId,
    placement: options.placement ?? DEFAULT_PLACEMENT[kind],
    strategy: "fixed",
    transform: false,
    platform: hubFloatingPlatform,
    whileElementsMounted: autoUpdate,
    middleware: middlewareFor(kind, options),
  });
  const { side, align } = sideAndAlign(floating.placement);
  const presence = useOverlayPresence(options.open, floating.refs.floating, floating.isPositioned);

  // The transform origin follows the resolved placement (CSSOM, never a style attribute string).
  useLayoutEffect(() => {
    const element = floating.refs.floating.current;
    element?.style.setProperty("--hub-transform-origin", transformOrigin(side, align));
  }, [align, floating.refs.floating, presence.mounted, side]);

  // Ancestor scroll closes tooltips, menus, selects and comboboxes (design-system 7.3).
  useEffect(() => {
    if (!options.open || !CLOSE_ON_ANCESTOR_SCROLL.has(kind)) return;
    const onScroll = (event: Event) => {
      const reference = scrollAnchorRef.current?.current ?? floating.refs.domReference.current;
      const scroller = event.target;
      if (reference === null || !(scroller instanceof Node)) return;
      if (scroller === document || scroller.contains(reference)) {
        onOpenChangeRef.current(false, event, "ancestor-scroll");
      }
    };
    window.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => window.removeEventListener("scroll", onScroll, { capture: true });
  }, [floating.refs.domReference, kind, options.open]);

  const referenceHidden = floating.middlewareData.hide?.referenceHidden === true;
  return {
    ...floating,
    side,
    align,
    positionerProps: {
      ref: floating.refs.setFloating,
      style: floating.floatingStyles,
      "data-side": side,
      "data-align": align,
      "data-positioned": floating.isPositioned ? "" : undefined,
      "data-anchor-hidden": referenceHidden ? "" : undefined,
    },
    mounted: presence.mounted,
    status: presence.status,
  };
}

/** A time token (`--hub-motion-utility`) of `element`'s look, in milliseconds; 0 when unset. */
export function tokenTime(element: Element, name: string): number {
  const value = getComputedStyle(element).getPropertyValue(name).trim();
  const parsed = Number.parseFloat(value);
  if (!Number.isFinite(parsed)) return 0;
  return value.endsWith("ms") ? parsed : parsed * 1_000;
}

/**
 * The container transform (M2, design-system 8.2): `element` grows out of the
 * rectangle of the control it replaces, on the compositor (transform and
 * opacity only), over the look's `--hub-motion-utility` with
 * `--hub-ease-settle`. Nothing plays under reduced motion.
 */
export function playMorph(element: HTMLElement, from: DOMRect): Animation | null {
  if (document.documentElement.dataset.hubMotion === "reduced" || matchMedia("(prefers-reduced-motion: reduce)").matches) return null;
  const to = element.getBoundingClientRect();
  if (to.width === 0 || to.height === 0) return null;
  const style = getComputedStyle(element);
  const duration = tokenTime(element, "--hub-motion-morph");
  if (duration === 0) return null;
  const easing = style.getPropertyValue("--hub-ease-settle").trim() || "ease-out";
  // Map the box onto `from` about the element's own transform origin, so no
  // origin keyframe is needed (that would keep the animation off the compositor).
  const [originX = 0, originY = 0] = style.transformOrigin.split(" ").map((part) => Number.parseFloat(part));
  const scaleX = Math.max(0.05, from.width / to.width);
  const scaleY = Math.max(0.05, from.height / to.height);
  const x = from.left - to.left - originX * (1 - scaleX);
  const y = from.top - to.top - originY * (1 - scaleY);
  return element.animate(
    [
      { transform: `translate(${x}px, ${y}px) scale(${scaleX}, ${scaleY})`, opacity: 0 },
      { transform: "none", opacity: 1 },
    ],
    { duration, easing },
  );
}

/**
 * The frame morph (M2 without stretching): `element` grows out of the box of the control that
 * opened it, `from` -- its box moves and scales from there while its children keep their own size
 * inside it, clipped to it -- or, `out`, shrinks back into it and stays hidden until it unmounts.
 * The look's `--hub-motion-utility` in, `--hub-motion-control` out, along its standard (in) or
 * accelerating (out) curve, sampled so the compositor runs it (transform and opacity only).
 * Nothing plays under reduced motion; the returned animations are the exit an overlay waits for.
 */
export function playFrameMorph(element: HTMLElement, from: DOMRect, direction: "in" | "out"): Animation[] {
  if (document.documentElement.dataset.hubMotion === "reduced" || matchMedia("(prefers-reduced-motion: reduce)").matches) return [];
  const to = element.getBoundingClientRect();
  if (to.width === 0 || to.height === 0) return [];
  const duration = tokenTime(element, direction === "out" ? "--hub-motion-morph-out" : "--hub-motion-morph");
  if (duration === 0) return [];
  const style = getComputedStyle(element);
  const ease = easingCurve(style.getPropertyValue(direction === "in" ? "--hub-ease-standard" : "--hub-ease-in").trim());
  const zoom = element.offsetWidth > 0 ? to.width / element.offsetWidth : 1;
  const flip = boxFlip(from, to, zoom);
  const values = sampleCurve(ease).map((value) => (direction === "in" ? value : 1 - value));
  const timing: KeyframeAnimationOptions = { duration, easing: "linear", fill: direction === "in" ? "backwards" : "forwards" };
  const restore: (() => void)[] = [];
  const pin = (node: HTMLElement, property: "overflow" | "transformOrigin", value: string) => {
    const before = node.style[property];
    node.style[property] = value;
    restore.push(() => {
      node.style[property] = before;
    });
  };
  pin(element, "overflow", "hidden");
  pin(element, "transformOrigin", "0 0");
  const lastWidth = to.width / zoom;
  const lastHeight = to.height / zoom;
  const animations = [
    element.animate(curveKeyframes(values, (value) => ({ transform: flip.frame(value), opacity: morphOpacity(value) })), timing),
  ];
  for (const { node: child, box } of contentLayers(element)) {
    const offset = { x: (box.left - to.left) / zoom, y: (box.top - to.top) / zoom };
    const x = endAnchored(box, to) ? "end" : "start";
    const y = bottomAnchored(box, to) ? "end" : "start";
    pin(child, "transformOrigin", "0 0");
    animations.push(child.animate(curveKeyframes(values, (value) => ({
      transform: flip.edge(value, offset, lastWidth, lastHeight, x, y),
    })), timing));
  }
  void Promise.allSettled(animations.map((animation) => animation.finished)).then(() => {
    for (const undo of restore) undo();
  });
  return animations;
}

/**
 * Enter and exit for an overlay surface without a duration in script: the
 * surface mounts in `initial`, turns `open` on the first frame after it is
 * ready (positioned), and on close turns `close` and unmounts once the
 * animations its CSS started have finished (at once when there are none).
 * The clock of each transition is its first presented frame, never the
 * click (plan 2.5).
 */
/** Default overlays include their subtree; a coordinated dock may supply only its owned handles. */
export interface OverlayExitAnimation { finished: Promise<unknown> }
interface OverlayAnimationOwner { getAnimations(options?: GetAnimationsOptions): OverlayExitAnimation[] }
export function overlayExitAnimations(node: OverlayAnimationOwner | null, owned?: () => OverlayExitAnimation[]): OverlayExitAnimation[] {
  return owned?.() ?? (node === null ? [] : node.getAnimations({subtree:true}));
}

export async function finishOverlayExit(
  animations: readonly OverlayExitAnimation[], currentGeneration: () => number, generation: number, finish: () => void,
): Promise<void> {
  await Promise.allSettled(animations.map((animation) => animation.finished));
  if (currentGeneration() === generation) finish();
}

export function useOverlayPresence(
  open: boolean,
  element: RefObject<Element | null>,
  ready = true,
  ownedAnimations?: () => OverlayExitAnimation[],
): { mounted: boolean; status: OverlayStatus } {
  const [mounted, setMounted] = useState(open);
  const [status, setStatus] = useState<OverlayStatus>(open ? "initial" : "close");
  const generation = useRef(0);

  if (open && !mounted) setMounted(true);
  if (open && status === "close") setStatus("initial");
  if (!open && mounted && status !== "close") setStatus("close");

  // Reopening during an exit invalidates the exit's pending unmount.
  useLayoutEffect(() => {
    if (open) generation.current += 1;
  }, [open]);

  useEffect(() => {
    if (!open || !ready || status !== "initial") return;
    const frame = requestAnimationFrame(() => setStatus("open"));
    return () => cancelAnimationFrame(frame);
  }, [open, ready, status]);

  // The exit's animations are asked for in the next frame, where the style they start from is
  // computed for that frame anyway: asking in this commit would force a style pass in the middle
  // of it (a press that closes a tooltip and navigates paid that pass per overlay).
  useLayoutEffect(() => {
    if (open || !mounted) return undefined;
    generation.current += 1;
    const current = generation.current;
    const frame = requestAnimationFrame(() => {
      if (generation.current !== current) return;
      const animations = overlayExitAnimations(element.current, ownedAnimations);
      if (animations.length === 0) {
        setMounted(false);
        return;
      }
      void finishOverlayExit(animations, () => generation.current, current, () => setMounted(false));
    });
    return () => cancelAnimationFrame(frame);
  }, [element, mounted, open, ownedAnimations]);

  useEffect(
    () => () => {
      generation.current += 1;
    },
    [],
  );

  return { mounted: mounted || open, status };
}
