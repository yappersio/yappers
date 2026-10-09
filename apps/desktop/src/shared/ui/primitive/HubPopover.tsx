import { anatomyProps } from "../anatomy";
// Popover (design-system 6.25): a local non-modal dialog anchored to one
// trigger button. Keeps the existing contract: `pending` sets `aria-busy`;
// `dismissLocked` blocks dismissal during async work without trapping
// focus; initial focus goes to `[data-autofocus]` (or the older
// `[data-hub-initial-focus]`), then the first focusable, then the content;
// the portal preserves the React tree's Tab order. Enter or Space on the
// trigger toggles, Down moves into the content, Escape (through the layer
// stack) closes and returns focus to the trigger. `morphFrom` grows the
// surface out of its trigger (M2).

import { FloatingFocusManager, FloatingPortal, useMergeRefs } from "@floating-ui/react";
import { CloseIcon } from "../icons/HubIcons";
import {
  cloneElement,
  isValidElement,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEventHandler,
  type MouseEventHandler,
  type ReactElement,
  type ReactNode,
  type Ref,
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
  description,
  footer,
  closeLabel,
  size = "md",
  morphFrom = false,
  portal = true,
  defaultOpen = false,
  ownedElements,
}: {
  label: string;
  trigger: HubPopoverTrigger;
  renderContent(props: HubPopoverContentProps): ReactNode;
  disabled?: boolean;
  pending?: boolean;
  dismissLocked?: boolean;
  onOpenChange?(open: boolean): void;
  /** With a title, the popover draws its header (title, description, close button). */
  title?: string;
  description?: string;
  footer?: ReactNode;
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
}) {
  const staticSpecimen = !portal;
  const [open, setOpenState] = useState(staticSpecimen && defaultOpen);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const ownedRef = useRef(ownedElements);
  ownedRef.current = ownedElements;
  const returnToTrigger = useRef(false);
  const dismissLockedRef = useRef(dismissLocked);
  dismissLockedRef.current = dismissLocked;
  const root = useLayerRoot("floating");
  const titleId = useId();

  function setOpen(next: boolean, focus: "trigger" | "preserve" = "preserve") {
    if (next === open) return;
    if (!next && dismissLockedRef.current) return;
    returnToTrigger.current = !next && focus === "trigger";
    setOpenState(next);
    onOpenChange?.(next);
  }

  const floating = useHubFloating("popover", {
    open: open && !staticSpecimen,
    onOpenChange: (next, _event, reason) =>
      setOpen(next, reason === "escape-key" || reason === "click" ? "trigger" : "preserve"),
  });

  useLayer(open && !staticSpecimen, {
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

  useLayoutEffect(() => {
    if (disabled && open) setOpen(false);
  });

  // Floating UI 0.27's getInsideElements only controls aria/inert marking. Opt-in notices
  // therefore use this local focus predicate; every ordinary popover keeps the library policy.
  // Child menus/selects are reached through the controls in this surface, never an entire root.
  useLayoutEffect(() => {
    if (!open || ownedElements === undefined || dismissLocked) return;
    const inside = (target: Node): boolean => {
      if (trigger.current?.contains(target)) return true;
      const content = floating.refs.floating.current;
      const queue = [...(content === null ? [] : [content]), ...(ownedRef.current?.() ?? [])];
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
      setOpen(false, "preserve");
    };
    document.addEventListener("focusin", onFocus);
    return () => document.removeEventListener("focusin", onFocus);
  }, [dismissLocked, floating.refs.floating, open, ownedElements]);

  // Initial focus and the morph, once positioned (the first frame the surface shows).
  useLayoutEffect(() => {
    if (!open || staticSpecimen || floating.status !== "initial" || !floating.isPositioned) return;
    const content = floating.refs.floating.current?.querySelector<HTMLElement>('[data-part="content"]');
    if (content === null || content === undefined) return;
    if (morphFrom && trigger.current !== null) playMorph(content, trigger.current.getBoundingClientRect());
    initialFocusTarget(content).focus({ preventScroll: true });
  }, [floating.isPositioned, floating.refs.floating, floating.status, morphFrom, open, staticSpecimen]);

  function close({ focus = "preserve" }: HubPopoverCloseOptions = {}) {
    setOpen(false, focus);
  }

  const triggerRef = useMergeRefs<HTMLButtonElement>([trigger, floating.refs.setReference]);
  const triggerProps: HubPopoverTriggerProps = {
    ref: triggerRef,
    type: "button",
    disabled,
    "aria-haspopup": "dialog",
    "aria-expanded": open,
    "aria-controls": open ? `${titleId}-content` : undefined,
    "data-state": open ? "open" : "closed",
    onClick: () => {
      if (disabled || staticSpecimen) return;
      setOpen(!open, "trigger");
    },
    onKeyDown: (event) => {
      if (event.key !== "ArrowDown" || disabled || staticSpecimen) return;
      event.preventDefault();
      const content = floating.refs.floating.current?.querySelector<HTMLElement>('[data-part="content"]');
      if (open && content !== null && content !== undefined) initialFocusTarget(content).focus();
      else setOpen(true);
    },
  };

  const surface = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen
        ? { "data-side": "bottom" as const, "data-align": "end" as const, "data-positioned": "" }
        : floating.positionerProps)),
"data-scope": "popover",
"data-part": "positioner",
"data-static": staticSpecimen ? "" : undefined
})}
    >
      <section
        id={`${titleId}-content`}
        role="dialog"
        aria-label={title === undefined ? label : undefined}
        aria-labelledby={title === undefined ? undefined : titleId}
        aria-busy={pending || undefined}
        data-scope="popover"
        data-part="content"
        data-size={size}
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "bottom" : floating.side}
        data-busy={pending ? "" : undefined}
        tabIndex={-1} className="hub-has-scope hub-scope-popover hub-has-part hub-part-content"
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
        ? open && surface
        : floating.mounted && (
            <FloatingPortal root={root} preserveTabOrder>
              <FloatingFocusManager
                context={floating.context}
                disabled={!floating.isPositioned}
                modal={false}
                initialFocus={-1}
                returnFocus={false}
                closeOnFocusOut={!dismissLocked && ownedElements === undefined}
                getInsideElements={() => ownedRef.current?.() ?? []}
              >
                {surface}
              </FloatingFocusManager>
            </FloatingPortal>
          )}
    </>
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
