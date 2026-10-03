import { anatomyProps } from "../anatomy";
// HoverCard (design-system 6.25): a non-modal dialog that opens after
// 600 ms of hover or on keyboard focus, and closes 200 ms after the pointer
// leaves, with a safe polygon so the pointer can travel onto it. It is never
// the only path to its actions: the same actions exist in a context menu.

import {
  FloatingPortal,
  safePolygon,
  type Placement,
  useFocus,
  useHover,
  useInteractions,
  useMergeRefs,
} from "@floating-ui/react";
import { cloneElement, useId, useRef, useState, type ReactElement, type ReactNode, type Ref } from "react";

import { useLayer } from "./layerStack";
import { useHubFloating } from "./useHubFloating";
import { useLayerRoot } from "./useLayerRoot";

/** Hover time before the card opens, and grace after the pointer leaves (logic timers). */
export const HOVER_CARD_OPEN_DELAY_MS = 600;
export const HOVER_CARD_CLOSE_DELAY_MS = 200;

export interface HubHoverCardProps {
  /** The card's accessible name. */
  label: string;
  /** The anchor: one focusable element (a name, an avatar button). */
  children: ReactElement<{ ref?: Ref<HTMLElement> }>;
  content: ReactNode;
  size?: "sm" | "md" | "lg";
  /** Overrides the hover card's placement (below the anchor, start-aligned). */
  placement?: Placement;
  onOpenChange?(open: boolean): void;
  /** `false`: a static specimen (galleries, markup tests), rendered in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
}

export function HubHoverCard({
  label,
  children,
  content,
  size = "md",
  placement,
  onOpenChange,
  portal = true,
  defaultOpen = false,
}: HubHoverCardProps) {
  const staticSpecimen = !portal;
  const [open, setOpenState] = useState(staticSpecimen && defaultOpen);
  const anchorRef = useRef<HTMLElement | null>(null);
  const id = useId();
  const root = useLayerRoot("floating");

  function setOpen(next: boolean) {
    if (next === open) return;
    setOpenState(next);
    onOpenChange?.(next);
  }

  const floating = useHubFloating("hover-card", {
    open: open && !staticSpecimen,
    placement,
    onOpenChange: (next) => setOpen(next),
  });
  const hover = useHover(floating.context, {
    enabled: !staticSpecimen,
    mouseOnly: true,
    delay: { open: HOVER_CARD_OPEN_DELAY_MS, close: HOVER_CARD_CLOSE_DELAY_MS },
    handleClose: safePolygon({ blockPointerEvents: false }),
  });
  const focus = useFocus(floating.context, { enabled: !staticSpecimen, visibleOnly: true });
  const { getReferenceProps, getFloatingProps } = useInteractions([hover, focus]);

  useLayer(open && !staticSpecimen, {
    kind: "hover-card",
    element: () => floating.refs.floating.current,
    inside: (target) => anchorRef.current?.contains(target) ?? false,
    onDismiss: () => setOpen(false),
    opener: anchorRef.current,
    returnFocus: () => floating.refs.floating.current?.contains(document.activeElement) ?? false,
  });

  const mergedRef = useMergeRefs<HTMLElement>([anchorRef, floating.refs.setReference, children.props.ref ?? null]);
  const anchor = cloneElement(children, {
    ...getReferenceProps(children.props as Record<string, unknown>),
    ref: mergedRef,
  });

  const surface = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen
        ? { "data-side": "bottom" as const, "data-align": "start" as const, "data-positioned": "" }
        : floating.positionerProps)),
...((staticSpecimen ? {} : getFloatingProps())),
"data-scope": "hover-card",
"data-part": "positioner",
"data-static": staticSpecimen ? "" : undefined
})}
    >
      <section
        id={`${id}-card`}
        role="dialog"
        aria-label={label}
        data-scope="hover-card"
        data-part="content"
        data-size={size}
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "bottom" : floating.side} className="hub-has-scope hub-scope-hover-card hub-has-part hub-part-content"
      >
        {content}
      </section>
    </div>
  );

  return (
    <>
      {anchor}
      {staticSpecimen
        ? open && surface
        : floating.mounted && <FloatingPortal root={root}>{surface}</FloatingPortal>}
    </>
  );
}
