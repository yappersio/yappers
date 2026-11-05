import { anatomyClass } from "../anatomy";
import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";

import { ChevronGlyph } from "./HubDisclosure";
import { isAppShortcutChord } from "./toolbarModel";

export interface HubAccordionItem {
  id: string;
  trigger: ReactNode;
  content: ReactNode;
  disabled?: boolean;
  /** Skips the animated height for this item's content (design-system 6.30). */
  heavy?: boolean;
}

export interface HubAccordionProps {
  items: readonly HubAccordionItem[];
  /** "single": at most one item open at a time. "multiple": any number. */
  mode?: "single" | "multiple";
  /** The open item ids. */
  value: readonly string[];
  onValueChange(value: readonly string[]): void;
  /** In "single" mode, whether the open item can close to none (default true). */
  collapsible?: boolean;
  className?: string;
}

/**
 * Grouped disclosures (design-system 6.30): `Up`/`Down`/`Home`/`End` move
 * focus between headers (`<h3>`), on top of each header's own native
 * Enter/Space toggle.
 */
export function HubAccordion({ items, mode = "single", value, onValueChange, collapsible = true, className }: HubAccordionProps) {
  const groupId = useId();
  const rootRef = useRef<HTMLDivElement>(null);

  const toggle = (id: string) => {
    const isOpen = value.includes(id);
    if (mode === "multiple") {
      onValueChange(isOpen ? value.filter((openId) => openId !== id) : [...value, id]);
      return;
    }
    if (isOpen) {
      onValueChange(collapsible ? [] : value);
      return;
    }
    onValueChange([id]);
  };

  const enabledIds = () => items.flatMap((item) => (item.disabled === true ? [] : [item.id]));

  const focusHeader = (id: string) => {
    rootRef.current?.querySelector<HTMLButtonElement>(`[data-part="header"][data-value="${cssEscape(id)}"]`)?.focus();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (isAppShortcutChord(event)) return; // the app's own shortcuts (design-system 8.4)
    const enabled = enabledIds();
    if (enabled.length === 0) return;
    let targetId: string | undefined;
    if (event.key === "ArrowDown") targetId = enabled[(enabled.indexOf(items[index].id) + 1 + enabled.length) % enabled.length];
    else if (event.key === "ArrowUp") {
      const position = enabled.indexOf(items[index].id);
      targetId = enabled[(position === -1 ? 0 : position - 1 + enabled.length) % enabled.length];
    } else if (event.key === "Home") targetId = enabled[0];
    else if (event.key === "End") targetId = enabled[enabled.length - 1];
    if (targetId === undefined) return;
    event.preventDefault();
    focusHeader(targetId);
  };

  return (
    <div ref={rootRef} className={anatomyClass("accordion", "root", ["hub-accordion", className].filter(Boolean).join(" "))} data-scope="accordion" data-part="root">
      {items.map((item, index) => {
        const open = value.includes(item.id);
        const contentId = `${groupId}-content-${item.id}`;
        return (
          <div
            key={item.id}
            data-scope="accordion"
            data-part="item"
            data-state={open ? "open" : "closed"} className="hub-has-scope hub-scope-accordion hub-has-part hub-part-item"
          >
            <h3 data-scope="accordion" data-part="item-heading" className="hub-has-scope hub-scope-accordion hub-has-part hub-part-item-heading">
              <button
                type="button"
                id={`${groupId}-header-${item.id}`}
                aria-expanded={open}
                aria-controls={contentId}
                disabled={item.disabled}
                data-scope="accordion"
                data-part="header"
                data-value={item.id}
                onClick={() => toggle(item.id)}
                onKeyDown={(event) => handleKeyDown(event, index)} className="hub-has-scope hub-scope-accordion hub-has-part hub-part-header"
              >
                <span data-scope="accordion" data-part="indicator" aria-hidden="true" className="hub-has-scope hub-scope-accordion hub-has-part hub-part-indicator">
                  <ChevronGlyph />
                </span>
                <span data-type="row-title">{item.trigger}</span>
              </button>
            </h3>
            <div
              id={contentId}
              role="region"
              aria-labelledby={`${groupId}-header-${item.id}`}
              hidden={!open}
              data-scope="accordion"
              data-part="content"
              data-heavy={item.heavy === true ? "" : undefined} className="hub-has-scope hub-scope-accordion hub-has-part hub-part-content"
            >
              <div data-scope="accordion" data-part="content-inner" className="hub-has-scope hub-scope-accordion hub-has-part hub-part-content-inner">
                {item.content}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}

function cssEscape(value: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(value) : value.replace(/["\\]/g, "\\$&");
}
