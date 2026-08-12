import {
  cloneElement,
  isValidElement,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type KeyboardEventHandler,
  type MouseEvent,
  type MouseEventHandler,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";

import { GlassSurface } from "../material/Surfaces";
import { HubButton, HubIconButton } from "./HubButton";
import { HubPortal } from "./HubPortal";
import {
  edgeEnabledMenuIndex,
  nextEnabledMenuIndex,
} from "./menuModel";
import { targetDefersToDesktopContextMenu } from "./desktopContextMenuModel";
import { useDismissibleLayer } from "./useDismissibleLayer";

export interface HubMenuItem {
  id: string;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
  onSelect(): void | Promise<void>;
}

export interface ContextMenuPosition {
  x: number;
  y: number;
}

export interface ContextMenuSize {
  width: number;
  height: number;
}

export interface ContextMenuViewport {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface MenuAnchorRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface HubMenuTriggerProps {
  ref: RefObject<HTMLButtonElement | null>;
  type: "button";
  "aria-haspopup": "menu";
  "aria-expanded": boolean;
  "aria-controls": string | undefined;
  onClick: MouseEventHandler<HTMLButtonElement>;
  onKeyDown: KeyboardEventHandler<HTMLButtonElement>;
}

export type HubMenuTrigger =
  | {
      kind: "icon";
      icon: ReactNode;
      size?: "compact" | "default";
    }
  | {
      kind: "custom";
      render(
        props: HubMenuTriggerProps,
      ): ReactElement<HubMenuTriggerProps, "button">;
    };

export interface HubContextMenuTargetProps {
  "aria-label": string;
  "aria-haspopup"?: "menu";
  "aria-expanded"?: boolean;
  "aria-controls"?: string;
  onContextMenu?: MouseEventHandler<HTMLElement>;
  onKeyDown?: KeyboardEventHandler<HTMLElement>;
}

export function clampContextMenuPosition(
  position: ContextMenuPosition,
  menu: ContextMenuSize,
  viewport: ContextMenuViewport,
  gutter: number,
): ContextMenuPosition {
  const safeGutter = Number.isFinite(gutter) && gutter >= 0 ? gutter : 0;
  const left = viewport.left + safeGutter;
  const top = viewport.top + safeGutter;
  const right = viewport.left + viewport.width - safeGutter;
  const bottom = viewport.top + viewport.height - safeGutter;
  return {
    x: Math.min(Math.max(position.x, left), Math.max(left, right - menu.width)),
    y: Math.min(Math.max(position.y, top), Math.max(top, bottom - menu.height)),
  };
}

export function clampMenuAnchorPosition(
  anchor: MenuAnchorRect,
  menu: ContextMenuSize,
  viewport: ContextMenuViewport,
  gutter: number,
): ContextMenuPosition {
  const safeGutter = Number.isFinite(gutter) && gutter >= 0 ? gutter : 0;
  const viewportTop = viewport.top + safeGutter;
  const viewportBottom = viewport.top + viewport.height - safeGutter;
  const below = anchor.bottom + safeGutter;
  const above = anchor.top - safeGutter - menu.height;
  const spaceBelow = viewportBottom - below;
  const spaceAbove = anchor.top - safeGutter - viewportTop;
  return clampContextMenuPosition(
    {
      x: anchor.right - menu.width,
      y: spaceBelow >= menu.height || spaceBelow >= spaceAbove ? below : above,
    },
    menu,
    viewport,
    safeGutter,
  );
}

export function HubMenu({
  label,
  items,
  trigger: triggerKind,
}: {
  label: string;
  items: readonly HubMenuItem[];
  trigger?: HubMenuTrigger;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const menuId = useId();
  const triggerProps: HubMenuTriggerProps = {
    ref: trigger,
    type: "button",
    "aria-haspopup": "menu",
    "aria-expanded": open,
    "aria-controls": open ? menuId : undefined,
    onClick: () => {
      trigger.current?.focus({ preventScroll: true });
      setOpen((value) => !value);
    },
    onKeyDown: (event) => {
      if (event.key !== "ArrowDown") return;
      event.preventDefault();
      setOpen(true);
    },
  };

  const triggerElement =
    triggerKind === undefined ? (
      <HubButton variant="quiet" {...triggerProps}>
        {label}
      </HubButton>
    ) : triggerKind.kind === "icon" ? (
      <HubIconButton
        {...triggerProps}
        label={label}
        size={triggerKind.size}
      >
        {triggerKind.icon}
      </HubIconButton>
    ) : (
      requiredCustomTrigger(triggerKind.render(triggerProps), triggerProps)
    );

  return (
    <span
      className="hub-menu-anchor"
      onPointerDownCapture={(event) => {
        if (open && trigger.current?.contains(event.target as Node)) {
          event.stopPropagation();
        }
      }}
    >
      {triggerElement}
      {open && (
        triggerKind === undefined ? (
          <MenuLayer
            id={menuId}
            label={label}
            layerRef={menu}
            items={items}
            onClose={() => setOpen(false)}
          />
        ) : (
          <PortaledMenuLayer
            id={menuId}
            label={label}
            layerRef={menu}
            items={items}
            anchorRef={trigger}
            restoreFocusOnAction={false}
            onClose={() => setOpen(false)}
          />
        )
      )}
    </span>
  );
}

function requiredCustomTrigger(
  element: ReactElement<HubMenuTriggerProps, "button">,
  props: HubMenuTriggerProps,
) {
  if (!isValidElement(element) || element.type !== "button") {
    throw new Error("HubMenu custom trigger must render one button");
  }
  return cloneElement(element, props);
}

export function HubContextMenu({
  label,
  items,
  children,
  renderTarget,
  focusFallback,
  disabled = false,
}: {
  label: string;
  items: readonly HubMenuItem[];
  children?: ReactNode;
  renderTarget?(props: HubContextMenuTargetProps): ReactNode;
  focusFallback?(): HTMLElement | null;
  disabled?: boolean;
}) {
  const [position, setPosition] = useState<ContextMenuPosition | null>(null);
  const menu = useRef<HTMLDivElement>(null);
  const menuId = useId();

  function openAt(x: number, y: number) {
    if (disabled) return;
    setPosition({ x, y });
  }

  function handleContextMenu(event: MouseEvent<HTMLElement>) {
    if (disabled) return;
    if (targetDefersToDesktopContextMenu(event.target)) return;
    event.preventDefault();
    const eventTarget =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>(
            'button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
          )
        : null;
    const fallback = focusFallback?.() ?? null;
    const focusTarget =
      eventTarget !== null && event.currentTarget.contains(eventTarget)
        ? eventTarget
        : fallback !== null && event.currentTarget.contains(fallback)
          ? fallback
        : event.currentTarget;
    focusTarget.focus({ preventScroll: true });
    openAt(event.clientX, event.clientY);
  }

  function handleTargetKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (disabled) return;
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) {
      return;
    }
    if (targetDefersToDesktopContextMenu(event.target)) return;
    event.preventDefault();
    const rect = event.currentTarget.getBoundingClientRect();
    openAt(rect.left + rect.width / 2, rect.top + rect.height / 2);
  }

  useLayoutEffect(() => {
    if (disabled && position !== null) setPosition(null);
  }, [disabled, position]);

  const targetProps: HubContextMenuTargetProps = disabled
    ? { "aria-label": label }
    : {
        "aria-label": label,
        "aria-haspopup": "menu",
        "aria-expanded": position !== null,
        "aria-controls": position === null ? undefined : menuId,
        onContextMenu: handleContextMenu,
        onKeyDown: handleTargetKeyDown,
      };

  return (
    <>
      {renderTarget === undefined ? (
        <div
          className="hub-context-target"
          {...targetProps}
          tabIndex={0}
        >
          {children}
        </div>
      ) : (
        renderTarget(targetProps)
      )}
      {!disabled && position !== null && (
        <PortaledMenuLayer
          id={menuId}
          label={label}
          layerRef={menu}
          items={items}
          position={position}
          onClose={() => setPosition(null)}
        />
      )}
    </>
  );
}

interface MenuLayerProps {
  id: string;
  label: string;
  items: readonly HubMenuItem[];
  position?: { x: number; y: number };
  anchorRef?: RefObject<HTMLButtonElement | null>;
  restoreFocusOnAction?: boolean;
  layerRef: RefObject<HTMLDivElement | null>;
  onClose(): void;
}

function PortaledMenuLayer(props: MenuLayerProps) {
  return (
    <HubPortal>
      <MenuLayer {...props} />
    </HubPortal>
  );
}

function MenuLayer({
  id,
  label,
  items,
  position,
  anchorRef,
  restoreFocusOnAction = true,
  layerRef,
  onClose,
}: MenuLayerProps) {
  const [resolvedPosition, setResolvedPosition] = useState(position);
  const [pending, setPending] = useState(false);
  const actionGeneration = useRef(0);
  const restoreFocus = useRef(true);

  useEffect(
    () => () => {
      actionGeneration.current += 1;
    },
    [],
  );

  useDismissibleLayer({
    container: layerRef,
    onDismiss: (reason) => {
      restoreFocus.current = reason === "escape";
      onClose();
    },
    restoreFocus,
  });

  useLayoutEffect(() => {
    const buttons = [
      ...(layerRef.current?.querySelectorAll<HTMLButtonElement>(
        '[role="menuitem"]',
      ) ?? []),
    ];
    const active = document.activeElement;
    if (buttons.some((button) => button === active && !button.disabled)) return;
    const first = edgeEnabledMenuIndex(items, "first");
    if (first >= 0) buttons[first]?.focus();
  }, [items, layerRef]);

  useLayoutEffect(() => {
    if (position === undefined && anchorRef === undefined) return;
    const element = layerRef.current;
    if (element === null) return;
    const viewport = window.visualViewport;
    let frame: number | null = null;

    const measure = () => {
      const rect = element.getBoundingClientRect();
      const rootZoom = contextMenuRootZoom();
      const menuSize =
        anchorRef === undefined
          ? { width: rect.width, height: rect.height }
          : { width: rect.width / rootZoom, height: rect.height / rootZoom };
      const viewportBounds = visualViewportBounds(rootZoom);
      const gutter = contextMenuViewportGutter(element);
      const anchor = anchorRef?.current?.getBoundingClientRect();
      const next =
        anchor === undefined
          ? clampContextMenuPosition(
              position!,
              menuSize,
              viewportBounds,
              gutter,
            )
          : clampMenuAnchorPosition(
              {
                left: anchor.left / rootZoom,
                top: anchor.top / rootZoom,
                right: anchor.right / rootZoom,
                bottom: anchor.bottom / rootZoom,
              },
              menuSize,
              viewportBounds,
              gutter,
            );
      setResolvedPosition((current) =>
        current?.x === next.x && current.y === next.y ? current : next,
      );
    };
    const scheduleMeasure = () => {
      if (frame !== null) window.cancelAnimationFrame(frame);
      frame = window.requestAnimationFrame(() => {
        frame = null;
        measure();
      });
    };

    measure();
    window.addEventListener("resize", scheduleMeasure);
    window.addEventListener("scroll", scheduleMeasure, true);
    viewport?.addEventListener("resize", scheduleMeasure);
    viewport?.addEventListener("scroll", scheduleMeasure);
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(scheduleMeasure);
    observer?.observe(element);
    if (anchorRef?.current !== null && anchorRef?.current !== undefined) {
      observer?.observe(anchorRef.current);
    }
    return () => {
      window.removeEventListener("resize", scheduleMeasure);
      window.removeEventListener("scroll", scheduleMeasure, true);
      viewport?.removeEventListener("resize", scheduleMeasure);
      viewport?.removeEventListener("scroll", scheduleMeasure);
      observer?.disconnect();
      if (frame !== null) window.cancelAnimationFrame(frame);
    };
  }, [anchorRef, layerRef, position]);

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const buttons = [
      ...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    ];
    const current = buttons.findIndex((button) => button === document.activeElement);
    let next = -1;
    if (event.key === "ArrowDown") {
      next = nextEnabledMenuIndex(items, current, 1);
    } else if (event.key === "ArrowUp") {
      next = nextEnabledMenuIndex(items, current, -1);
    } else if (event.key === "Home") {
      next = edgeEnabledMenuIndex(items, "first");
    } else if (event.key === "End") {
      next = edgeEnabledMenuIndex(items, "last");
    } else if (event.key === "Tab") {
      restoreFocus.current = false;
      onClose();
      return;
    } else {
      return;
    }
    event.preventDefault();
    buttons[next]?.focus();
  }

  return (
    <GlassSurface
      surfaceRef={layerRef}
      id={id}
      material="floating"
      className={
        anchorRef !== undefined
          ? "hub-menu hub-anchored-menu"
          : position === undefined
            ? "hub-menu"
            : "hub-menu hub-context-menu"
      }
      role="menu"
      aria-label={label}
      aria-busy={pending || undefined}
      style={
        position === undefined && anchorRef === undefined
          ? undefined
          : {
              left: (resolvedPosition ?? position)?.x ?? 0,
              top: (resolvedPosition ?? position)?.y ?? 0,
            }
      }
      onKeyDown={handleKeyDown}
    >
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          role="menuitem"
          disabled={pending || item.disabled}
          onClick={() => {
            restoreFocus.current = restoreFocusOnAction;
            const result = item.onSelect();
            if (result === undefined) {
              onClose();
              return;
            }
            const generation = actionGeneration.current + 1;
            actionGeneration.current = generation;
            setPending(true);
            const settle = () => {
              if (actionGeneration.current === generation) onClose();
            };
            void result.then(settle, settle);
          }}
        >
          {item.icon}
          <span>{item.label}</span>
        </button>
      ))}
    </GlassSurface>
  );
}

export function HubContextMenuLayer({
  label,
  items,
  position,
  onClose,
}: {
  label: string;
  items: readonly HubMenuItem[];
  position: ContextMenuPosition;
  onClose(): void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const menuId = useId();
  return (
    <HubPortal>
      <MenuLayer
        id={menuId}
        label={label}
        layerRef={menu}
        items={items}
        position={position}
        onClose={onClose}
      />
    </HubPortal>
  );
}

function visualViewportBounds(scale = 1): ContextMenuViewport {
  const viewport = window.visualViewport;
  return {
    left: (viewport?.offsetLeft ?? 0) / scale,
    top: (viewport?.offsetTop ?? 0) / scale,
    width: (viewport?.width ?? window.innerWidth) / scale,
    height: (viewport?.height ?? window.innerHeight) / scale,
  };
}

function contextMenuRootZoom(): number {
  const value = Number.parseFloat(getComputedStyle(document.documentElement).zoom);
  return Number.isFinite(value) && value > 0 ? value : 1;
}

function contextMenuViewportGutter(element: HTMLElement): number {
  const value = Number.parseFloat(
    getComputedStyle(element).getPropertyValue(
      "--hub-context-menu-viewport-gutter",
    ),
  );
  return Number.isFinite(value) && value >= 0 ? value : 0;
}
