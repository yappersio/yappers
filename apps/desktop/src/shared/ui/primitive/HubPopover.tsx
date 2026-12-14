import { anatomyProps } from "../anatomy";
// Popover (design-system 6.25): a local non-modal dialog anchored to one
// trigger button. Keeps the existing contract: `pending` sets `aria-busy`;
// `dismissLocked` blocks dismissal during async work without trapping
// focus; initial focus goes to `[data-autofocus]` (or the older
// `[data-hub-initial-focus]`), then the first focusable, then the content;
// the portal preserves the React tree's Tab order. Enter or Space on the
// trigger toggles, Down moves into the content, Escape (through the layer
// stack) closes and returns focus to the trigger. `morphFrom` grows the
// surface out of its trigger (M2). `hoverPreview` shows it on pointer enter
// without moving focus; a click then pins it.

import { FloatingFocusManager, FloatingPortal } from "@floating-ui/react";
import { CloseIcon } from "../icons/HubIcons";
import {
  cloneElement,
  isValidElement,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEventHandler,
  type MouseEventHandler,
  type PointerEventHandler,
  type ReactElement,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";

import { useLayer } from "../overlay/layerStack";
import { playMorph, useHubFloating } from "../overlay/useHubFloating";
import { useLayerRoot } from "../overlay/useLayerRoot";

export interface HubPopoverTriggerProps {
  ref: Ref<HTMLButtonElement>;
  type: "button";
  disabled: boolean;
  "aria-haspopup": "dialog";
  "aria-expanded": boolean;
  "aria-controls": string | undefined;
  "data-state": "open" | "closed";
  onClick: MouseEventHandler<HTMLButtonElement>;
  onPointerEnter: PointerEventHandler<HTMLButtonElement>;
  onPointerLeave: PointerEventHandler<HTMLButtonElement>;
  onKeyDown: KeyboardEventHandler<HTMLButtonElement>;
}

export interface HubPopoverCloseOptions {
  focus?: "trigger" | "preserve";
}

export interface HubPopoverContentProps {
  close(options?: HubPopoverCloseOptions): void;
}

export interface HubPopoverTrigger {
  render(props: HubPopoverTriggerProps): ReactElement<HubPopoverTriggerProps, "button">;
}

const FOCUSABLE =
  "button:not([disabled]), input:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";

function initialFocusTarget(container: HTMLElement): HTMLElement {
  return (
    container.querySelector<HTMLElement>("[data-autofocus], [data-hub-initial-focus]") ??
    container.querySelector<HTMLElement>(FOCUSABLE) ??
    container
  );
}

export function HubPopover({
  label,
  trigger: triggerDefinition,
  renderContent,
  disabled = false,
  pending = false,
  dismissLocked = false,
  onOpenChange,
  title,
  headerActions,
  description,
  footer,
  closeLabel,
  size = "md",
  morphFrom = true,
  portal = true,
  defaultOpen = false,
  ownedElements,
  lightFocus = false,
  hoverPreview = false,
}: {
  label: string;
  trigger: HubPopoverTrigger;
  renderContent(props: HubPopoverContentProps): ReactNode;
  disabled?: boolean;
  pending?: boolean;
  dismissLocked?: boolean;
  onOpenChange?(open: boolean): void;
  /**
   * Hovering the trigger shows the surface without moving focus; clicking
   * pins it open until an outside press or Escape, and leaving closes only
   * the unpinned preview.
   */
  hoverPreview?: boolean;
  /** With a title, the popover draws its header (title, description, close button). */
  title?: string;
  description?: string;
  footer?: ReactNode;
  /** Controls the header holds between the heading and the close button; only with a title. */
  headerActions?: ReactNode;
  /** The header's close button label; the button shows only with a title. */
  closeLabel?: string;
  /** Inline size: sm 240, md 320, lg 400. */
  size?: "sm" | "md" | "lg";
  /** Grow the surface out of its trigger (M2), for a control that becomes this popover. */
  morphFrom?: boolean;
  /** `false`: a static specimen (galleries, markup tests), rendered in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
  /** Related portaled notices remain inside for pointer and non-modal focus dismissal. */
  ownedElements?(): Element[];
  /**
   * A large non-modal surface (the emoji picker, #139): no focus manager, whose outside marking
   * writes an attribute on every element of the page at each open; focus leaving the surface
   * still closes it (the local focus watch), and the portal keeps the tab order.
   */
  lightFocus?: boolean;
}) {
  const staticSpecimen = !portal;
  const [open, setOpenState] = useState(staticSpecimen && defaultOpen);
  /** A hover preview, never pinned: it draws and allows outside dismissal without taking focus. */
  const [preview, setPreviewState] = useState(false);
  const surfaceOpen = open || preview;
  // The floating surface (positioning, the layer, focus management) mounts when the popover first
  // opens and goes once its exit has played: a closed popover costs its trigger alone, and a
  // timeline holds one per message row.
  const [surfaceMounted, setSurfaceMounted] = useState(false);
  if (surfaceOpen && !staticSpecimen && !surfaceMounted) setSurfaceMounted(true);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const content = useRef<HTMLElement | null>(null);
  const returnToTrigger = useRef(false);
  const dismissLockedRef = useRef(dismissLocked);
  dismissLockedRef.current = dismissLocked;
  const hoverClose = useRef<number | null>(null);
  const titleId = useId();

  function clearHoverClose() {
    if (hoverClose.current !== null) {
      window.clearTimeout(hoverClose.current);
      hoverClose.current = null;
    }
  }

  function setPreview(next: boolean) {
    if (!hoverPreview) return;
    // A morph can briefly cover the pointer and fire leave then enter: the
    // enter always cancels the pending close, even while already previewing.
    if (next) clearHoverClose();
    if (next !== preview) setPreviewState(next);
  }

  function schedulePreviewClose() {
    if (!hoverPreview || open || !preview) return;
    clearHoverClose();
    hoverClose.current = window.setTimeout(() => {
      hoverClose.current = null;
      if (!dismissLockedRef.current) setPreviewState(false);
    }, 180);
  }

  useEffect(() => clearHoverClose, []);

  function setOpen(next: boolean, focus: "trigger" | "preserve" = "preserve") {
    if (!next && dismissLockedRef.current) return;
    if (!next && !open && !preview) return;
    if (next === open && next) return;
    clearHoverClose();
    setPreviewState(false);
    returnToTrigger.current = !next && focus === "trigger";
    setOpenState(next);
    onOpenChange?.(next);
  }

  useLayoutEffect(() => {
    if (disabled && surfaceOpen) setOpen(false);
  });

  function close({ focus = "preserve" }: HubPopoverCloseOptions = {}) {
    setOpen(false, focus);
  }

  const triggerProps: HubPopoverTriggerProps = {
    ref: trigger,
    type: "button",
    disabled,
    "aria-haspopup": "dialog",
    "aria-expanded": surfaceOpen,
    "aria-controls": surfaceOpen ? `${titleId}-content` : undefined,
    "data-state": surfaceOpen ? "open" : "closed",
    onClick: () => {
      if (disabled || staticSpecimen) return;
      setOpen(!open, "trigger");
    },
    onPointerEnter: () => {
      if (disabled || staticSpecimen || open) return;
      setPreview(true);
    },
    onPointerLeave: () => {
      if (disabled || staticSpecimen) return;
      schedulePreviewClose();
    },
    onKeyDown: (event) => {
      if (event.key !== "ArrowDown" || disabled || staticSpecimen) return;
      event.preventDefault();
      if (surfaceOpen && content.current !== null) initialFocusTarget(content.current).focus();
      else setOpen(true);
    },
  };

  const surface = (positioner: Record<string, unknown>, status: string, side: string) => (
    <div
      {...anatomyProps("div", {
        ...positioner,
        "data-scope": "popover",
        "data-part": "positioner",
      })}
    >
      <section
        ref={content}
        id={`${titleId}-content`}
        role="dialog"
        aria-label={title === undefined ? label : undefined}
        aria-labelledby={title === undefined ? undefined : titleId}
        aria-busy={pending || undefined}
        data-scope="popover"
        data-part="content"
        data-size={size}
        data-state="open"
        data-status={status}
        data-side={side}
        data-busy={pending ? "" : undefined}
        tabIndex={-1}
        onPointerEnter={() => { if (!open) setPreview(true); }}
        onPointerLeave={schedulePreviewClose}
        className="hub-has-scope hub-scope-popover hub-has-part hub-part-content"
      >
        {title !== undefined && (
          <header data-scope="popover" data-part="header" className="hub-has-scope hub-scope-popover hub-has-part hub-part-header">
            <div data-scope="popover" data-part="heading" className="hub-has-scope hub-scope-popover hub-has-part hub-part-heading">
              <h2 id={titleId} data-scope="popover" data-part="title" className="hub-has-scope hub-scope-popover hub-has-part hub-part-title">
                {title}
              </h2>
              {description !== undefined && (
                <p data-scope="popover" data-part="description" className="hub-has-scope hub-scope-popover hub-has-part hub-part-description">
                  {description}
                </p>
              )}
            </div>
            {headerActions !== undefined && (
              <div data-scope="popover" data-part="header-actions" className="hub-has-scope hub-scope-popover hub-has-part hub-part-header-actions">
                {headerActions}
              </div>
            )}
            {closeLabel !== undefined && (
              <button
                type="button"
                aria-label={closeLabel}
                data-scope="popover"
                data-part="close"
                disabled={dismissLocked}
                onClick={() => close({ focus: "trigger" })} className="hub-has-scope hub-scope-popover hub-has-part hub-part-close"
              >
                <CloseIcon aria-hidden="true" size={16} />
              </button>
            )}
          </header>
        )}
        <div data-scope="popover" data-part="body" className="hub-has-scope hub-scope-popover hub-has-part hub-part-body">
          {renderContent({ close })}
        </div>
        {footer !== undefined && (
          <footer data-scope="popover" data-part="footer" className="hub-has-scope hub-scope-popover hub-has-part hub-part-footer">
            {footer}
          </footer>
        )}
      </section>
    </div>
  );

  return (
    <>
      {requiredPopoverTrigger(triggerDefinition.render(triggerProps), triggerProps)}
      {staticSpecimen
        ? open && surface({ "data-side": "bottom", "data-align": "end", "data-positioned": "", "data-static": "" }, "open", "bottom")
        : surfaceMounted && (
            <PopoverSurface
              open={surfaceOpen}
              focusOnOpen={open}
              trigger={trigger}
              content={content}
              dismissLocked={dismissLocked}
              dismissLockedRef={dismissLockedRef}
              returnToTrigger={returnToTrigger}
              morphFrom={morphFrom}
              ownedElements={ownedElements}
              lightFocus={lightFocus}
              setOpen={setOpen}
              onExited={() => setSurfaceMounted(false)}
              surface={surface}
            />
          )}
    </>
  );
}

/** The positioned, focus-managed surface of an open (or closing) popover, in the floating layer. */
function PopoverSurface({
  open,
  focusOnOpen,
  trigger,
  content,
  dismissLocked,
  dismissLockedRef,
  returnToTrigger,
  morphFrom,
  ownedElements,
  lightFocus,
  setOpen,
  onExited,
  surface,
}: {
  open: boolean;
  /** Pinned rather than hovered: only then does opening take focus. */
  focusOnOpen: boolean;
  trigger: RefObject<HTMLButtonElement | null>;
  content: RefObject<HTMLElement | null>;
  dismissLocked: boolean;
  dismissLockedRef: RefObject<boolean>;
  returnToTrigger: RefObject<boolean>;
  morphFrom: boolean;
  ownedElements: (() => Element[]) | undefined;
  lightFocus: boolean;
  setOpen(next: boolean, focus?: "trigger" | "preserve"): void;
  /** The exit has played: the surface may unmount. */
  onExited(): void;
  surface(positioner: Record<string, unknown>, status: string, side: string): ReactNode;
}) {
  const root = useLayerRoot("floating");
  const ownedRef = useRef(ownedElements);
  ownedRef.current = ownedElements;
  const setOpenRef = useRef(setOpen);
  setOpenRef.current = setOpen;
  const floating = useHubFloating("popover", {
    open,
    onOpenChange: (next, _event, reason) =>
      setOpen(next, reason === "escape-key" || reason === "click" ? "trigger" : "preserve"),
  });
  const setReference = floating.refs.setReference;
  useLayoutEffect(() => {
    setReference(trigger.current);
  }, [setReference, trigger]);

  useLayer(open, {
    kind: "popover",
    element: () => floating.refs.floating.current,
    inside: (target) => (trigger.current?.contains(target) ?? false) ||
      (ownedRef.current?.().some((element) => element.contains(target)) ?? false),
    locked: () => dismissLockedRef.current,
    onDismiss: (reason) => setOpen(false, reason === "escape" ? "trigger" : "preserve"),
    opener: trigger.current,
    returnFocus: () => returnToTrigger.current,
    focusFallback: () => trigger.current,
  });

  // Floating UI 0.27's getInsideElements only controls aria/inert marking. Opt-in notices
  // therefore use this local focus predicate; every ordinary popover keeps the library policy.
  // Child menus/selects are reached through the controls in this surface, never an entire root.
  useLayoutEffect(() => {
    if (!open || (ownedElements === undefined && !lightFocus) || dismissLocked) return;
    const inside = (target: Node): boolean => {
      if (trigger.current?.contains(target)) return true;
      const floatingElement = floating.refs.floating.current;
      const queue = [...(floatingElement === null ? [] : [floatingElement]), ...(ownedRef.current?.() ?? [])];
      const visited = new Set<Element>();
      for (const element of queue) {
        if (visited.has(element)) continue;
        visited.add(element);
        if (element.contains(target)) return true;
        for (const control of element.querySelectorAll("[aria-controls]")) {
          for (const id of (control.getAttribute("aria-controls") ?? "").split(/\s+/)) {
            const child = document.getElementById(id);
            if (child !== null && !visited.has(child)) queue.push(child);
          }
        }
      }
      return false;
    };
    const onFocus = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof Node) ||
        (target instanceof Element && target.hasAttribute("data-floating-ui-focus-guard")) ||
        inside(target)) return;
      setOpenRef.current(false, "preserve");
    };
    document.addEventListener("focusin", onFocus);
    return () => document.removeEventListener("focusin", onFocus);
  }, [dismissLocked, floating.refs.floating, lightFocus, open, ownedElements, trigger]);

  // Initial focus and the morph, once positioned (the first frame the surface shows).
  useLayoutEffect(() => {
    if (!open || floating.status !== "initial" || !floating.isPositioned) return;
    const element = content.current;
    if (element === null) return;
    if (morphFrom && trigger.current !== null) {
      const morph = playMorph(element, trigger.current.getBoundingClientRect());
      if (morph !== null) {
        // While it grows out of its trigger the surface covers it: a press there meanwhile is the
        // trigger's (a quick click on a hover preview pins it), not the surface's.
        element.style.pointerEvents = "none";
        const settle = () => element.style.removeProperty("pointer-events");
        morph.finished.then(settle, settle);
      }
    }
    if (focusOnOpen) initialFocusTarget(element).focus({ preventScroll: true });
  }, [content, floating.isPositioned, floating.status, focusOnOpen, morphFrom, open, trigger]);

  const exited = !floating.mounted;
  useEffect(() => {
    if (exited) onExited();
  }, [exited, onExited]);

  if (exited) return null;
  return (
    <FloatingPortal root={root} preserveTabOrder>
      <FloatingFocusManager
        context={floating.context}
        disabled={!floating.isPositioned || lightFocus}
        modal={false}
        initialFocus={-1}
        returnFocus={false}
        closeOnFocusOut={!dismissLocked && ownedElements === undefined}
        getInsideElements={() => ownedRef.current?.() ?? []}
      >
        {surface(floating.positionerProps, floating.status, floating.side) as ReactElement}
      </FloatingFocusManager>
    </FloatingPortal>
  );
}

function requiredPopoverTrigger(
  element: ReactElement<HubPopoverTriggerProps, "button">,
  props: HubPopoverTriggerProps,
) {
  if (!isValidElement(element) || element.type !== "button") {
    throw new Error("HubPopover trigger must render one button");
  }
  return cloneElement(element, props);
}
