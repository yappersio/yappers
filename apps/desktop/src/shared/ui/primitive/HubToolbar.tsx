import { anatomyClass } from "../anatomy";
import { cloneElement, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactElement } from "react";

import {
  isAppShortcutChord,
  toolbarInitialFocus,
  toolbarMoveFocus,
  toolbarRovingStop,
  type ToolbarItem as ToolbarModelItem,
  type ToolbarOrientation,
} from "./toolbarModel";

export interface HubToolbarItem {
  id: string;
  /** Usually a `HubIconButton`; cloned with the roving `tabIndex` (design-system 6.37). */
  content: ReactElement<{ tabIndex?: number }>;
  disabled?: boolean;
}

export interface HubToolbarProps {
  items: readonly HubToolbarItem[];
  label: string;
  orientation?: ToolbarOrientation;
  className?: string;
}

/**
 * An APG toolbar with roving tabindex (design-system 6.37). The message
 * toolbar's own absolute positioning (at the message's top-end corner, shown
 * on hover and `:focus-within`) is the owner's job, in CSS. The roving stop
 * follows focus however it arrives (a pointer press too), and falls back to
 * the first enabled item when its item disappears or disables, so the
 * toolbar never leaves the tab order.
 */
export function HubToolbar({ items, label, orientation = "horizontal", className }: HubToolbarProps) {
  const modelItems: ToolbarModelItem[] = items.map((item) => ({ id: item.id, disabled: item.disabled }));
  const [requestedId, setFocusId] = useState(() => toolbarInitialFocus(modelItems) ?? "");
  const focusId = toolbarRovingStop(modelItems, requestedId) ?? "";
  const rootRef = useRef<HTMLDivElement>(null);

  const handleFocus = (event: FocusEvent<HTMLDivElement>) => {
    const id = (event.target as HTMLElement).closest<HTMLElement>("[data-toolbar-item]")?.dataset.toolbarItem;
    if (id !== undefined && id !== requestedId) setFocusId(id);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    // Keys from a portaled layer (a popover an item opened) bubble here through
    // React; they belong to that layer, as do keys it already handled.
    if (event.defaultPrevented || !event.currentTarget.contains(event.target as Node)) return;
    const next = toolbarMoveFocus(modelItems, focusId, event.key, orientation);
    if (next === null) return;
    event.preventDefault();
    setFocusId(next);
    rootRef.current?.querySelector<HTMLElement>(`[data-toolbar-item="${cssEscape(next)}"] [tabindex]`)?.focus();
  };

  return (
    <div
      ref={rootRef}
      role="toolbar"
      aria-label={label}
      aria-orientation={orientation}
      className={anatomyClass("toolbar", "root", ["hub-toolbar", className].filter(Boolean).join(" "))}
      data-scope="toolbar"
      data-part="root"
      onKeyDown={handleKeyDown}
      onFocusCapture={handleFocus}
    >
      {items.map((item) => (
        <span key={item.id} data-toolbar-item={item.id} data-scope="toolbar" data-part="item" className="hub-has-scope hub-scope-toolbar hub-has-part hub-part-item">
          {cloneElement(item.content, { tabIndex: item.id === focusId ? 0 : -1 })}
        </span>
      ))}
    </div>
  );
}

function cssEscape(value: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(value) : value.replace(/["\\]/g, "\\$&");
}
