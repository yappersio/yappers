import {
  FloatingFocusManager,
  FloatingPortal,
  autoUpdate,
  flip,
  offset,
  platform,
  shift,
  useClick,
  useDismiss,
  useFloating,
  useInteractions,
  useMergeRefs,
  useRole,
  type OpenChangeReason,
  type Platform,
  type Rect,
} from "@floating-ui/react";
import {
  cloneElement,
  isValidElement,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEventHandler,
  type MouseEventHandler,
  type ReactElement,
  type ReactNode,
  type Ref,
} from "react";

import { GlassSurface } from "../material/Surfaces";

export interface HubPopoverTriggerProps {
  ref: Ref<HTMLButtonElement>;
  type: "button";
  disabled: boolean;
  "aria-haspopup": "dialog";
  "aria-expanded": boolean;
  "aria-controls": string | undefined;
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
  render(
    props: HubPopoverTriggerProps,
  ): ReactElement<HubPopoverTriggerProps, "button">;
}

/**
 * Local non-modal dialog. Floating UI owns viewport positioning and logical
 * React-tree Tab order across the portal. `pending` reports work;
 * `dismissLocked` prevents dismissal without trapping focus.
 */
export function HubPopover({
  label,
  trigger: triggerDefinition,
  renderContent,
  disabled = false,
  pending = false,
  dismissLocked = false,
  onOpenChange,
}: {
  label: string;
  trigger: HubPopoverTrigger;
  renderContent(props: HubPopoverContentProps): ReactNode;
  disabled?: boolean;
  pending?: boolean;
  dismissLocked?: boolean;
  onOpenChange?(open: boolean): void;
}) {
  const [open, setOpen] = useState(false);
  const [focusTriggerRequest, setFocusTriggerRequest] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const appliedFocusTriggerRequest = useRef(0);
  const dismissLockedRef = useRef(dismissLocked);
  dismissLockedRef.current = dismissLocked;

  const { context, floatingStyles, isPositioned, refs } = useFloating({
    open,
    onOpenChange(nextOpen, _event, reason) {
      if (nextOpen === open || (open && !nextOpen && dismissLockedRef.current))
        return;
      if (!nextOpen && shouldReturnFocus(reason)) {
        setFocusTriggerRequest((request) => request + 1);
      }
      setOpen(nextOpen);
      onOpenChange?.(nextOpen);
    },
    placement: "bottom-end",
    strategy: "fixed",
    transform: false,
    platform: hubPopoverPlatform,
    whileElementsMounted: autoUpdate,
    middleware: [offset(8), flip({ padding: 8 }), shift({ padding: 8 })],
  });
  const click = useClick(context, {
    enabled: !disabled && (!open || !dismissLocked),
  });
  const dismiss = useDismiss(context, {
    enabled: !dismissLocked,
  });
  const role = useRole(context, { role: "dialog" });
  const { getFloatingProps, getReferenceProps } = useInteractions([
    click,
    dismiss,
    role,
  ]);
  const triggerRef = useMergeRefs([trigger, refs.setReference]);

  useLayoutEffect(() => {
    if (!disabled || !open) return;
    setOpen(false);
    onOpenChange?.(false);
  }, [disabled, onOpenChange, open]);
  useLayoutEffect(() => {
    if (open || appliedFocusTriggerRequest.current === focusTriggerRequest)
      return;
    appliedFocusTriggerRequest.current = focusTriggerRequest;
    trigger.current?.focus({ preventScroll: true });
  }, [focusTriggerRequest, open]);

  function requestClose({ focus = "preserve" }: HubPopoverCloseOptions = {}) {
    if (!open || dismissLockedRef.current) return;
    if (focus === "trigger") {
      setFocusTriggerRequest((request) => request + 1);
    }
    setOpen(false);
    onOpenChange?.(false);
  }

  const referenceProps = getReferenceProps({
    type: "button",
    disabled,
    "aria-haspopup": "dialog",
    "aria-expanded": open,
    "aria-controls": open ? context.floatingId : undefined,
    onKeyDown(event) {
      if (event.key !== "ArrowDown") return;
      event.preventDefault();
      if (open) focusPopover(refs.floating.current);
      else {
        setOpen(true);
        onOpenChange?.(true);
      }
    },
  }) as Omit<HubPopoverTriggerProps, "ref">;
  const triggerProps: HubPopoverTriggerProps = {
    ...referenceProps,
    ref: triggerRef,
  };

  return (
    <span className="hub-popover-anchor">
      {requiredPopoverTrigger(
        triggerDefinition.render(triggerProps),
        triggerProps,
      )}
      {open && (
        <FloatingPortal preserveTabOrder>
          <FloatingFocusManager
            context={context}
            disabled={!isPositioned}
            modal={false}
            returnFocus={false}
            closeOnFocusOut={!dismissLocked}
          >
            <GlassSurface
              as="section"
              surfaceRef={refs.setFloating}
              id={context.floatingId}
              material="floating"
              className="hub-popover"
              aria-label={label}
              aria-busy={pending || undefined}
              data-positioned={isPositioned}
              tabIndex={-1}
              style={floatingStyles}
              {...getFloatingProps()}
            >
              {renderContent({ close: requestClose })}
            </GlassSurface>
          </FloatingFocusManager>
        </FloatingPortal>
      )}
    </span>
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

function shouldReturnFocus(reason: OpenChangeReason | undefined) {
  return (
    reason === "escape-key" ||
    reason === "click" ||
    reason === "reference-press"
  );
}

function focusPopover(container: HTMLElement | null) {
  if (container === null) return;
  (
    container.querySelector<HTMLElement>("[data-hub-initial-focus]") ??
    container.querySelector<HTMLElement>(
      "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])",
    ) ??
    container
  ).focus({ preventScroll: true });
}

const hubPopoverPlatform: Platform = {
  ...platform,
  async getElementRects(args) {
    const rects = await platform.getElementRects.call(this, args);
    return {
      reference: scaleRect(rects.reference, popoverRootZoom()),
      floating: rects.floating,
    };
  },
  async getClippingRect(args) {
    return scaleRect(
      await platform.getClippingRect.call(this, args),
      popoverRootZoom(),
    );
  },
};

function scaleRect(rect: Rect, scale: number): Rect {
  if (scale === 1) return rect;
  return {
    x: rect.x / scale,
    y: rect.y / scale,
    width: rect.width / scale,
    height: rect.height / scale,
  };
}

function popoverRootZoom() {
  const zoom = Number.parseFloat(
    getComputedStyle(document.documentElement).zoom,
  );
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}
