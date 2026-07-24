import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { GlassSurface } from "../material/Surfaces";
import { HubButton } from "./HubButton";
import { HubPortal } from "./HubPortal";
import {
  edgeEnabledMenuIndex,
  nextEnabledMenuIndex,
} from "./menuModel";
import { useDismissibleLayer } from "./useDismissibleLayer";

export interface HubMenuItem {
  id: string;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
  onSelect(): void;
}

export function HubMenu({
  label,
  items,
}: {
  label: string;
  items: readonly HubMenuItem[];
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const menuId = useId();

  return (
    <span className="hub-menu-anchor">
      <HubButton
        ref={trigger}
        variant="quiet"
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        onClick={() => setOpen((value) => !value)}
      >
        {label}
      </HubButton>
      {open && (
        <MenuLayer
          id={menuId}
          layerRef={menu}
          items={items}
          onClose={() => setOpen(false)}
        />
      )}
    </span>
  );
}

export function HubContextMenu({
  label,
  items,
  children,
}: {
  label: string;
  items: readonly HubMenuItem[];
  children: ReactNode;
}) {
  const [position, setPosition] = useState<{ x: number; y: number } | null>(null);
  const target = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const menuId = useId();

  function openAt(x: number, y: number) {
    setPosition({ x, y });
  }

  function handleContextMenu(event: MouseEvent<HTMLDivElement>) {
    event.preventDefault();
    openAt(event.clientX, event.clientY);
  }

  function handleTargetKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) {
      return;
    }
    event.preventDefault();
    const rect = event.currentTarget.getBoundingClientRect();
    openAt(rect.left + rect.width / 2, rect.top + rect.height / 2);
  }

  return (
    <>
      <div
        ref={target}
        className="hub-context-target"
        tabIndex={0}
        aria-label={label}
        aria-haspopup="menu"
        aria-controls={position === null ? undefined : menuId}
        onContextMenu={handleContextMenu}
        onKeyDown={handleTargetKeyDown}
      >
        {children}
      </div>
      {position !== null && (
        <HubPortal>
          <MenuLayer
            id={menuId}
            layerRef={menu}
            items={items}
            position={position}
            onClose={() => setPosition(null)}
          />
        </HubPortal>
      )}
    </>
  );
}

interface MenuLayerProps {
  id: string;
  items: readonly HubMenuItem[];
  position?: { x: number; y: number };
  layerRef: RefObject<HTMLDivElement | null>;
  onClose(): void;
}

function MenuLayer({
  id,
  items,
  position,
  layerRef,
  onClose,
}: MenuLayerProps) {
  useDismissibleLayer({
    container: layerRef,
    onDismiss: onClose,
  });

  useEffect(() => {
    const first = edgeEnabledMenuIndex(items, "first");
    if (first >= 0) {
      layerRef.current
        ?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')
        [first]?.focus();
    }
  }, [items, layerRef]);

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
      className={position === undefined ? "hub-menu" : "hub-menu hub-context-menu"}
      role="menu"
      style={position === undefined ? undefined : { left: position.x, top: position.y }}
      onKeyDown={handleKeyDown}
    >
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          role="menuitem"
          disabled={item.disabled}
          onClick={() => {
            item.onSelect();
            onClose();
          }}
        >
          {item.icon}
          <span>{item.label}</span>
        </button>
      ))}
    </GlassSurface>
  );
}
