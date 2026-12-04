import { anatomyProps } from "../anatomy";
// Tooltip (design-system 6.24): replaces the banned `title` attribute.
// Kinds: `label` (a visual duplicate of an accessible name, hidden from
// assistive technology), `description` (linked by `aria-describedby` while
// open) and `truncation` (opens only when the anchor's text is clipped).
// Opens after 500 ms of hover once the pointer has rested 120 ms, at once on
// keyboard focus and at once for neighbours while a tooltip was just open
// (the delay group); closes 100 ms after the pointer leaves unless it
// travels onto the tooltip (WCAG 1.4.13). Escape (through the layer stack),
// any press and an ancestor scroll close it. Portaled into the tooltip layer.
// `disabled` keeps the anchor and the tree shape but never opens (a tooltip
// that applies only in some states must not remount its anchor).
// `revealOnPress` is for an anchor that is no control: a touch or pen press
// opens it too, and it stays open as the finger lifts, until the next press.

import { FloatingPortal, useMergeRefs, type Placement } from "@floating-ui/react";
import {
  cloneElement,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent,
  type PointerEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";

import { useLayer } from "../overlay/layerStack";
import { useHubFloating } from "../overlay/useHubFloating";
import { useLayerRoot } from "../overlay/useLayerRoot";
import { HubKbd } from "./HubKbd";

export type TooltipKind = "label" | "description" | "truncation";

/** Hover time before a tooltip opens (logic timers of design-system 6.24). */
export const TOOLTIP_OPEN_DELAY_MS = 500;
/** The pointer must rest this long before the open delay may complete. */
export const TOOLTIP_REST_MS = 120;
/** Grace after the pointer leaves, so it can travel onto the tooltip. */
export const TOOLTIP_CLOSE_DELAY_MS = 100;
/** A neighbour opens at once this long after a tooltip closed. */
export const TOOLTIP_GROUP_WARM_MS = 300;

/** The delay group: open tooltips and when the last one closed. */
const group = { open: 0, closedAt: -Infinity };

function groupWarm(now: number): boolean {
  return group.open > 0 || now - group.closedAt < TOOLTIP_GROUP_WARM_MS;
}

interface AnchorProps {
  ref?: Ref<HTMLElement>;
  "data-tooltip"?: TooltipKind;
  "aria-describedby"?: string;
  onPointerEnter?(event: PointerEvent<HTMLElement>): void;
  onPointerMove?(event: PointerEvent<HTMLElement>): void;
  onPointerLeave?(event: PointerEvent<HTMLElement>): void;
  onPointerDown?(event: PointerEvent<HTMLElement>): void;
  onFocus?(event: FocusEvent<HTMLElement>): void;
  onBlur?(event: FocusEvent<HTMLElement>): void;
}

export interface HubTooltipProps {
  /** Defaults to `label`: the tooltip repeats the anchor's accessible name. */
  kind?: TooltipKind;
  content?: ReactNode;
  /** The existing string API; the same as `content`. */
  label?: string;
  /** Key names shown after the content ("Ctrl", "K"). */
  shortcut?: readonly string[];
  children: ReactElement<AnchorProps>;
  /** `false`: a static specimen (galleries, markup tests), rendered in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
  /** Never opens while set; an open tooltip closes. The anchor is rendered the same. */
  disabled?: boolean;
  /** An anchor that is no control: a touch or pen press opens it too (it has no hover). */
  revealOnPress?: boolean;
  /** Overrides the side, where the default one would cover a neighbour's text. */
  placement?: Placement;
}

function isClipped(anchor: HTMLElement): boolean {
  const target = anchor.matches("[data-truncate]")
    ? anchor
    : (anchor.querySelector<HTMLElement>("[data-truncate]") ?? anchor);
  return target.scrollWidth > target.clientWidth || target.scrollHeight > target.clientHeight + 1;
}

export function HubTooltip({
  kind = "label",
  content,
  label,
  shortcut,
  children,
  portal = true,
  defaultOpen = false,
  disabled = false,
  revealOnPress = false,
  placement,
}: HubTooltipProps) {
  const staticSpecimen = !portal;
  const [openState, setOpenState] = useState(staticSpecimen && defaultOpen);
  const open = openState && !disabled;
  // The floating surface (positioning, the layer) mounts when the tooltip first opens and goes
  // once its exit has played, so a closed tooltip costs its anchor's handlers alone: a timeline
  // holds hundreds of icon buttons, each with one.
  const [surfaceMounted, setSurfaceMounted] = useState(false);
  if (open && !staticSpecimen && !surfaceMounted) setSurfaceMounted(true);
  const id = useId();
  const anchorRef = useRef<HTMLElement | null>(null);
  const timer = useRef<number | null>(null);
  const enteredAt = useRef(0);
  const body = content ?? label;

  function clearTimer() {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  }

  function setOpen(next: boolean) {
    clearTimer();
    if (next && disabled) return;
    if (next && kind === "truncation" && anchorRef.current !== null && !isClipped(anchorRef.current)) return;
    setOpenState(next);
  }

  function closeLater() {
    clearTimer();
    timer.current = window.setTimeout(() => setOpen(false), TOOLTIP_CLOSE_DELAY_MS);
  }

  useEffect(() => {
    if (!open || staticSpecimen) return;
    group.open += 1;
    return () => {
      group.open -= 1;
      group.closedAt = performance.now();
    };
  }, [open, staticSpecimen]);

  useEffect(() => clearTimer, []);

  useEffect(() => {
    if (disabled) setOpenState(false);
  }, [disabled]);

  function openAt(at: number) {
    clearTimer();
    timer.current = window.setTimeout(() => setOpen(true), Math.max(0, at - performance.now()));
  }

  const props = children.props;
  const mergedRef = useMergeRefs<HTMLElement>([anchorRef, props.ref ?? null]);
  const anchor = cloneElement(children, {
    ref: mergedRef,
    // Marks an anchor whose text a tooltip can show in full (capture.mjs's `--wrap-report`).
    "data-tooltip": disabled ? undefined : kind,
    "aria-describedby":
      kind === "description" && open
        ? [props["aria-describedby"], `${id}-tooltip`].filter(Boolean).join(" ")
        : props["aria-describedby"],
    onPointerEnter(event: PointerEvent<HTMLElement>) {
      props.onPointerEnter?.(event);
      if (event.pointerType !== "mouse" || staticSpecimen) return;
      const now = performance.now();
      if (groupWarm(now)) {
        setOpen(true);
        return;
      }
      enteredAt.current = now;
      openAt(now + TOOLTIP_OPEN_DELAY_MS);
    },
    onPointerMove(event: PointerEvent<HTMLElement>) {
      props.onPointerMove?.(event);
      if (event.pointerType !== "mouse" || open || staticSpecimen || timer.current === null) return;
      openAt(Math.max(enteredAt.current + TOOLTIP_OPEN_DELAY_MS, performance.now() + TOOLTIP_REST_MS));
    },
    onPointerLeave(event: PointerEvent<HTMLElement>) {
      props.onPointerLeave?.(event);
      // A finger leaves as it lifts: a pressed tooltip stays until the next press elsewhere.
      if (staticSpecimen || (revealOnPress && event.pointerType !== "mouse")) return;
      if (open) closeLater();
      else clearTimer();
    },
    onPointerDown(event: PointerEvent<HTMLElement>) {
      props.onPointerDown?.(event);
      if (revealOnPress && event.pointerType !== "mouse" && !staticSpecimen) setOpen(true);
    },
    onFocus(event: FocusEvent<HTMLElement>) {
      props.onFocus?.(event);
      if (!staticSpecimen && (event.target as HTMLElement).matches(":focus-visible")) setOpen(true);
    },
    onBlur(event: FocusEvent<HTMLElement>) {
      props.onBlur?.(event);
      if (!staticSpecimen) setOpen(false);
    },
  });

  const surface = (
    <TooltipContent id={id} kind={kind} body={body} shortcut={shortcut} status="open" side="top" />
  );
  return (
    <>
      {anchor}
      {staticSpecimen
        ? open && (
            <div
              {...anatomyProps("div", {
                "data-side": "top" as const,
                "data-align": "center" as const,
                "data-positioned": "",
                "data-scope": "tooltip",
                "data-part": "positioner",
                "data-static": "",
              })}
            >
              {surface}
            </div>
          )
        : surfaceMounted && (
            <FloatingTooltip
              anchor={anchorRef}
              open={open}
              id={id}
              kind={kind}
              body={body}
              shortcut={shortcut}
              onOpenChange={setOpen}
              placement={placement}
              onRest={clearTimer}
              onLeave={closeLater}
              onExited={() => setSurfaceMounted(false)}
            />
          )}
    </>
  );
}

interface TooltipContentProps {
  id: string;
  kind: TooltipKind;
  body: ReactNode;
  shortcut: readonly string[] | undefined;
  status: string;
  side: string;
}

function TooltipContent({ id, kind, body, shortcut, status, side }: TooltipContentProps) {
  return (
    <div
      id={`${id}-tooltip`}
      role="tooltip"
      aria-hidden={kind === "description" ? undefined : true}
      data-scope="tooltip"
      data-part="content"
      data-kind={kind}
      data-status={status}
      data-side={side} className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-content"
    >
      <span data-scope="tooltip" data-part="label" className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-label">
        {body}
      </span>
      {shortcut !== undefined && shortcut.length > 0 && (
        <span data-scope="tooltip" data-part="shortcut" className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-shortcut">
          <HubKbd keys={shortcut} />
        </span>
      )}
    </div>
  );
}

/** The positioned surface of an open (or closing) tooltip, in the tooltip layer. */
function FloatingTooltip({
  anchor,
  open,
  onOpenChange,
  placement,
  onRest,
  onLeave,
  onExited,
  ...content
}: Omit<TooltipContentProps, "status" | "side"> & {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onOpenChange(next: boolean): void;
  placement: Placement | undefined;
  /** The pointer reached the surface: the close it was waiting for is cancelled. */
  onRest(): void;
  onLeave(): void;
  /** The exit has played: the surface may unmount. */
  onExited(): void;
}) {
  const root = useLayerRoot("tooltip");
  const floating = useHubFloating("tooltip", { open, onOpenChange, placement });
  const setReference = floating.refs.setReference;
  useLayoutEffect(() => {
    setReference(anchor.current);
  }, [anchor, setReference]);

  useLayer(open, {
    kind: "tooltip",
    transient: true,
    element: () => floating.refs.floating.current,
    onDismiss: () => onOpenChange(false),
  });

  const exited = !floating.mounted;
  useEffect(() => {
    if (exited) onExited();
  }, [exited, onExited]);

  if (exited) return null;
  return (
    <FloatingPortal root={root}>
      <div
        {...anatomyProps("div", {
          ...floating.positionerProps,
          "data-scope": "tooltip",
          "data-part": "positioner",
          "onPointerEnter": onRest,
          "onPointerLeave": onLeave,
        })}
      >
        <TooltipContent {...content} status={floating.status} side={floating.side} />
      </div>
    </FloatingPortal>
  );
}
