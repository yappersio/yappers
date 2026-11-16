// InfoTip (test 0.0.1 #48): the small (?) next to a label that names one of our own or a hard
// term. It is a real button: hover opens its note after a short rest, keyboard focus opens it at
// once, and a click or a tap pins it open until the next press elsewhere or Escape. The note is a
// non-modal surface in the floating layer (the hover-card material of the look), linked to the
// button by `aria-describedby` while open, so a screen reader hears it on focus.

import {
  FloatingPortal,
  safePolygon,
  useClick,
  useFocus,
  useHover,
  useInteractions,
} from "@floating-ui/react";
import { CircleHelp } from "lucide-react";
import { useId, useRef, useState, type ReactNode } from "react";

import { anatomyProps } from "../anatomy";
import { useI18n } from "../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../i18n/types";
import { useLayer } from "../overlay/layerStack";
import { useHubFloating } from "../overlay/useHubFloating";
import { useLayerRoot } from "../overlay/useLayerRoot";

/** Hover time before the note opens, and grace after the pointer leaves. */
export const INFO_TIP_OPEN_DELAY_MS = 150;
export const INFO_TIP_CLOSE_DELAY_MS = 200;

export function HubInfoTip({
  label,
  children,
  icon,
  className,
  placement = "top-start",
  size = "sm",
}: {
  /** The button's accessible name, e.g. "What is a relay?". */
  label: string;
  /** The note: one or two short sentences, or a short list. */
  children: ReactNode;
  /** The trigger glyph; the question mark unless a surface names its own icon. */
  icon?: ReactNode;
  /** Extra trigger classes for a surface that places the tip among its own actions. */
  className?: string;
  /** A control near a window edge opens its note into the room it has. */
  placement?: "top-start" | "bottom-start";
  /** The note's width: one or two short sentences (`sm`), or a short list (`md`). */
  size?: "sm" | "md";
}) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const anchorRef = useRef<HTMLButtonElement | null>(null);
  const root = useLayerRoot("floating");
  const floating = useHubFloating("hover-card", {
    open,
    placement,
    onOpenChange: (next) => setOpen(next),
  });
  const hover = useHover(floating.context, {
    mouseOnly: true,
    delay: { open: INFO_TIP_OPEN_DELAY_MS, close: INFO_TIP_CLOSE_DELAY_MS },
    handleClose: safePolygon({ blockPointerEvents: false }),
  });
  const focus = useFocus(floating.context, { visibleOnly: true });
  const click = useClick(floating.context, { stickIfOpen: true });
  const { getReferenceProps, getFloatingProps } = useInteractions([hover, focus, click]);

  useLayer(open, {
    kind: "hover-card",
    element: () => floating.refs.floating.current,
    inside: (target) => anchorRef.current?.contains(target) ?? false,
    onDismiss: () => setOpen(false),
    opener: anchorRef.current,
    returnFocus: () => false,
  });

  return (
    <>
      <button
        {...getReferenceProps({
          ref: (element: HTMLButtonElement | null) => {
            anchorRef.current = element;
            floating.refs.setReference(element);
          },
          type: "button",
          "aria-label": label,
          "aria-expanded": open,
          "aria-describedby": open ? `${id}-note` : undefined,
          // A label's (?) never submits or toggles the row it sits in.
          onClickCapture: (event) => event.stopPropagation(),
        })}
        data-scope="info-tip"
        data-part="trigger"
        data-state={open ? "open" : "closed"}
        className={["hub-has-scope hub-scope-info-tip hub-has-part hub-part-trigger", className].filter(Boolean).join(" ")}
      >
        {icon ?? <CircleHelp aria-hidden="true" />}
      </button>
      {floating.mounted && (
        <FloatingPortal root={root}>
          <div
            {...anatomyProps("div", {
              ...floating.positionerProps,
              ...getFloatingProps(),
              "data-scope": "hover-card",
              "data-part": "positioner",
            })}
          >
            <div
              id={`${id}-note`}
              role="tooltip"
              data-scope="hover-card"
              data-part="content"
              data-size={size}
              data-status={floating.status}
              data-side={floating.side}
              className="hub-has-scope hub-scope-hover-card hub-has-part hub-part-content"
            >
              <div
                data-scope="info-tip"
                data-part="note"
                data-type="body"
                className="hub-has-scope hub-scope-info-tip hub-has-part hub-part-note"
              >
                {children}
              </div>
            </div>
          </div>
        </FloatingPortal>
      )}
    </>
  );
}

type InfoTips = MessageCatalog["common"]["infoTips"];
/** A term with one fixed note in the catalog (`common.infoTips`). */
export type InfoTerm = {
  [Term in keyof InfoTips]: InfoTips[Term] extends { text: string } ? Term : never;
}[keyof InfoTips];

/** The (?) of one of our own terms, with its catalog note: one wording wherever it appears. */
export function HubTermTip({ term }: { term: InfoTerm }) {
  const tip = useI18n().messages.common.infoTips[term];
  return <HubInfoTip label={tip.label}>{tip.text}</HubInfoTip>;
}
