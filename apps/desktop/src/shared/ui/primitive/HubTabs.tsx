import { anatomyClass } from "../anatomy";
import { Activity, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { SlidingIndicator } from "./HubSegmented";
import { tabsMoveFocus, tabsNeighborAfterClose, type TabsOrientation } from "./tabsModel";
import { isAppShortcutChord } from "./toolbarModel";

export interface HubTabItem {
  id: string;
  label: ReactNode;
  icon?: ReactNode;
  badge?: ReactNode;
  disabled?: boolean;
  /** This tab may be closed; `onClose` must be given too (design-system 6.23). */
  closable?: boolean;
  content: ReactNode;
}

export interface HubTabsProps {
  items: readonly HubTabItem[];
  value: string;
  onValueChange(value: string): void;
  onClose?(id: string): void;
  /** "automatic" (default) switches content as focus moves; "manual" needs Enter/Space, for a trigger that queries the backend (design-system 6.23). */
  activation?: "automatic" | "manual";
  /** The tablist's accessible name. */
  label: string;
  /** The close button's accessible name, given the tab's own label. */
  closeLabel(tabLabel: string): string;
  orientation?: TabsOrientation;
  className?: string;
}

/**
 * design-system 6.23: panels stay mounted in `<Activity mode="hidden">` so
 * form state and scroll position survive a switch away and back; Delete
 * closes a closable tab and moves focus to `tabsNeighborAfterClose`.
 */
export function HubTabs({
  items,
  value,
  onValueChange,
  onClose,
  activation = "automatic",
  label,
  closeLabel,
  orientation = "horizontal",
  className,
}: HubTabsProps) {
  const [focusId, setFocusId] = useState(value);
  const listRef = useRef<HTMLDivElement>(null);
  const groupId = useId();

  useEffect(() => {
    setFocusId(value);
  }, [value]);

  const focusTab = (id: string) => {
    setFocusId(id);
    requestAnimationFrame(() => {
      listRef.current?.querySelector<HTMLElement>(`[data-part="trigger"][data-value="${cssEscape(id)}"]`)?.focus();
    });
  };

  const modelItems = items.map((item) => ({ id: item.id, disabled: item.disabled }));

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    if (event.key === "Delete") {
      const item = items.find((candidate) => candidate.id === focusId);
      if (item?.closable === true && onClose !== undefined) {
        event.preventDefault();
        const neighbor = tabsNeighborAfterClose(modelItems, focusId);
        onClose(item.id);
        if (neighbor !== null) focusTab(neighbor);
        return;
      }
    }
    if (event.key === "Enter" || event.key === " ") {
      if (activation === "manual" && !items.find((candidate) => candidate.id === focusId)?.disabled) {
        event.preventDefault();
        onValueChange(focusId);
      }
      return;
    }
    const next = tabsMoveFocus(modelItems, focusId, event.key, orientation);
    if (next === null) return;
    event.preventDefault();
    focusTab(next);
    if (activation === "automatic") onValueChange(next);
  };

  return (
    <div className={anatomyClass("tabs", "root", ["hub-tabs", className].filter(Boolean).join(" "))} data-scope="tabs" data-part="root">
      <div
        ref={listRef}
        role="tablist"
        aria-label={label}
        aria-orientation={orientation}
        data-scope="tabs"
        data-part="list"
        onKeyDown={handleKeyDown} className="hub-has-scope hub-scope-tabs hub-has-part hub-part-list"
      >
        {items.map((item) => {
          const selected = item.id === value;
          const closable = item.closable === true && onClose !== undefined;
          return (
            <div
              key={item.id}
              role="tab"
              id={`${groupId}-tab-${item.id}`}
              aria-selected={selected}
              aria-controls={`${groupId}-panel-${item.id}`}
              aria-disabled={item.disabled === true ? true : undefined}
              aria-keyshortcuts={closable ? "Delete" : undefined}
              tabIndex={item.id === focusId ? 0 : -1}
              data-scope="tabs"
              data-part="trigger"
              data-value={item.id}
              data-state={selected ? "open" : "closed"}
              onClick={() => {
                if (item.disabled === true) return;
                setFocusId(item.id);
                onValueChange(item.id);
              }}
              onFocus={() => setFocusId(item.id)} className="hub-has-scope hub-scope-tabs hub-has-part hub-part-trigger"
            >
              {item.icon !== undefined && (
                <span data-scope="tabs" data-part="trigger-icon" aria-hidden="true" className="hub-has-scope hub-scope-tabs hub-has-part hub-part-trigger-icon">
                  {item.icon}
                </span>
              )}
              <span data-scope="tabs" data-part="trigger-label" data-type="body" className="hub-has-scope hub-scope-tabs hub-has-part hub-part-trigger-label">
                {item.label}
              </span>
              {item.badge !== undefined && (
                <span data-scope="tabs" data-part="trigger-badge" className="hub-has-scope hub-scope-tabs hub-has-part hub-part-trigger-badge">
                  {item.badge}
                </span>
              )}
              {closable && (
                // Pointer-only: a tab's children are presentational, so the
                // button stays out of the tab's name and the accessibility
                // tree; Delete is the keyboard and assistive-technology path.
                <button
                  type="button"
                  aria-hidden="true"
                  aria-label={closeLabel(typeof item.label === "string" ? item.label : "")}
                  data-scope="tabs"
                  data-part="trigger-close"
                  tabIndex={-1}
                  onClick={(event) => {
                    event.stopPropagation();
                    const neighborId = tabsNeighborAfterClose(modelItems, item.id);
                    onClose(item.id);
                    if (neighborId !== null) focusTab(neighborId);
                  }} className="hub-has-scope hub-scope-tabs hub-has-part hub-part-trigger-close"
                >
                  <CloseGlyph />
                </button>
              )}
              {selected && (
                <SlidingIndicator
                  group={`tabs:${groupId}:indicator`}
                  data-scope="tabs"
                  data-part="indicator"
                  aria-hidden="true" className="hub-has-scope hub-scope-tabs hub-has-part hub-part-indicator"
                />
              )}
            </div>
          );
        })}
      </div>
      {items.map((item) => (
        <Activity key={item.id} mode={item.id === value ? "visible" : "hidden"}>
          <TabPanel id={`${groupId}-panel-${item.id}`} tabId={`${groupId}-tab-${item.id}`} hidden={item.id !== value}>
            {item.content}
          </TabPanel>
        </Activity>
      ))}
    </div>
  );
}

const FOCUSABLE = 'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

/**
 * `content` (design-system 6.23): `tabIndex=0` only while the panel holds no
 * focusable child, checked after every commit, so a panel that starts with
 * a form control adds no redundant tab stop before it.
 */
function TabPanel({ id, tabId, hidden, children }: { id: string; tabId: string; hidden: boolean; children: ReactNode }) {
  const panelRef = useRef<HTMLDivElement>(null);
  const [focusableInside, setFocusableInside] = useState(false);

  useEffect(() => {
    const next = panelRef.current?.querySelector(FOCUSABLE) != null;
    setFocusableInside((previous) => (previous === next ? previous : next));
  });

  return (
    <div
      ref={panelRef}
      role="tabpanel"
      id={id}
      aria-labelledby={tabId}
      tabIndex={focusableInside ? undefined : 0}
      hidden={hidden}
      data-scope="tabs"
      data-part="content" className="hub-has-scope hub-scope-tabs hub-has-part hub-part-content"
    >
      {children}
    </div>
  );
}

function CloseGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  );
}

function cssEscape(value: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(value) : value.replace(/["\\]/g, "\\$&");
}
