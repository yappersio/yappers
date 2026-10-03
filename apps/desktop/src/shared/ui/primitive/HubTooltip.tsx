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

import { FloatingPortal, useMergeRefs } from "@floating-ui/react";
import {
  cloneElement,
  useEffect,
  useId,
  useRef,
  useState,
  type FocusEvent,
  type PointerEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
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
  "aria-describedby"?: string;
  onPointerEnter?(event: PointerEvent<HTMLElement>): void;
  onPointerMove?(event: PointerEvent<HTMLElement>): void;
  onPointerLeave?(event: PointerEvent<HTMLElement>): void;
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
}: HubTooltipProps) {
  const staticSpecimen = !portal;
  const [openState, setOpenState] = useState(staticSpecimen && defaultOpen);
  const open = openState && !disabled;
  const id = useId();
  const anchorRef = useRef<HTMLElement | null>(null);
  const timer = useRef<number | null>(null);
  const enteredAt = useRef(0);
  const root = useLayerRoot("tooltip");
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

  const floating = useHubFloating("tooltip", {
    open: open && !staticSpecimen,
    onOpenChange: (next) => setOpen(next),
  });

  useLayer(open && !staticSpecimen, {
    kind: "tooltip",
    transient: true,
    element: () => floating.refs.floating.current,
    onDismiss: () => setOpen(false),
  });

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
  const mergedRef = useMergeRefs<HTMLElement>([anchorRef, floating.refs.setReference, props.ref ?? null]);
  const anchor = cloneElement(children, {
    ref: mergedRef,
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
      if (staticSpecimen) return;
      if (open) closeLater();
      else clearTimer();
    },
    onFocus(event: FocusEvent<HTMLElement>) {
      props.onFocus?.(event);
      if (!staticSpecimen && event.currentTarget.matches(":focus-visible")) setOpen(true);
    },
    onBlur(event: FocusEvent<HTMLElement>) {
      props.onBlur?.(event);
      if (!staticSpecimen) setOpen(false);
    },
  });

  const shown = staticSpecimen ? open : floating.mounted;
  const surface = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen
        ? { "data-side": "top" as const, "data-align": "center" as const, "data-positioned": "" }
        : floating.positionerProps)),
"data-scope": "tooltip",
"data-part": "positioner",
"data-static": staticSpecimen ? "" : undefined,
"onPointerEnter": clearTimer,
"onPointerLeave": () => {
        if (!staticSpecimen) closeLater();
      }
})}
    >
      <div
        id={`${id}-tooltip`}
        role="tooltip"
        aria-hidden={kind === "description" ? undefined : true}
        data-scope="tooltip"
        data-part="content"
        data-kind={kind}
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "top" : floating.side} className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-content"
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
    </div>
  );

  return (
    <>
      {anchor}
      {shown && (staticSpecimen ? surface : <FloatingPortal root={root}>{surface}</FloatingPortal>)}
    </>
  );
}
