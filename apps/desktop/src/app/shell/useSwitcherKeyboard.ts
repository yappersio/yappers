// The switcher's keyboard model (design-system 9.5): one roving tab stop.
// The arrows of both axes move it, wrapping, because a skin lays the items
// out as a row, a column or an arc and the shell never branches on the
// experience; Home and End jump to the ends, Enter or Space activates,
// Shift+F10 and the ContextMenu key open the item's menu, and printable
// characters run a locale-aware typeahead over the item names (the select's
// model, so both behave alike). Skins never handle keys themselves: the host
// builds each item's bindings from this.
//
// Every item is a stop: a skin with more Spaces than it can show scrolls
// them (useSwitcherScroller), and moving focus onto an item scrolls it in.

import { startTransition, useCallback, useRef, useState } from "react";

import { EMPTY_TYPEAHEAD, typeaheadStep, type Typeahead } from "../../shared/ui/overlay/selectModel";

export type SwitcherOrientation = "horizontal" | "vertical";

export interface SwitcherKey {
  key: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

export type SwitcherKeyAction =
  | { kind: "move"; index: number }
  | { kind: "activate" }
  | { kind: "menu" }
  | { kind: "typeahead"; char: string }
  | { kind: "none" };

/** What one key does on item `index` of `count` (pure). */
export function switcherKeyAction(event: SwitcherKey, index: number, count: number): SwitcherKeyAction {
  if (count === 0) return { kind: "none" };
  if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) return { kind: "menu" };
  if (event.ctrlKey || event.altKey || event.metaKey) return { kind: "none" };
  switch (event.key) {
    case "ArrowRight":
    case "ArrowDown":
      return { kind: "move", index: (index + 1) % count };
    case "ArrowLeft":
    case "ArrowUp":
      return { kind: "move", index: (index - 1 + count) % count };
    case "Home":
      return { kind: "move", index: 0 };
    case "End":
      return { kind: "move", index: count - 1 };
    case "Enter":
    case " ":
      return { kind: "activate" };
    default:
      return event.key.length === 1 ? { kind: "typeahead", char: event.key } : { kind: "none" };
  }
}

/** The item a typeahead character lands on, or -1 (pure). */
export function switcherTypeahead(
  labels: readonly string[],
  typeahead: Typeahead,
  char: string,
  now: number,
  from: number,
  locale: string,
): { index: number; typeahead: Typeahead } {
  const collator = new Intl.Collator(locale, { sensitivity: "base" });
  return typeaheadStep(
    labels.map((label) => ({ label })),
    typeahead,
    char,
    now,
    from,
    collator,
  );
}

export interface SwitcherKeyboard {
  /** The item holding the roving tab stop. */
  focusIndex: number;
  /** The item's element, for moving focus and measuring its rectangle. */
  register(index: number, element: HTMLElement | null): void;
  element(index: number): HTMLElement | null;
  /** Records focus arriving on an item (by pointer or Tab). */
  focused(index: number): void;
  /** Handles a key on item `index`; returns the action the host still has to run. */
  keyDown(index: number, event: SwitcherKey & { preventDefault(): void }): "activate" | "menu" | null;
}

/**
 * Roving focus over `labels.length` items. `initialIndex` is where the tab
 * stop starts (the current Space, else the first item).
 */
export function useSwitcherKeyboard(
  labels: readonly string[],
  initialIndex: number,
  locale: string,
): SwitcherKeyboard {
  const [chosen, setChosen] = useState<number | null>(null);
  const elements = useRef(new Map<number, HTMLElement>());
  const typeahead = useRef<Typeahead>(EMPTY_TYPEAHEAD);
  const count = labels.length;
  const wanted = chosen ?? initialIndex;
  const focusIndex = count === 0 ? 0 : Math.min(Math.max(wanted, 0), count - 1);

  const moveTo = useCallback((index: number) => {
    setChosen(index);
    elements.current.get(index)?.focus();
  }, []);

  return {
    focusIndex,
    register(index, element) {
      if (element === null) elements.current.delete(index);
      else elements.current.set(index, element);
    },
    element: (index) => elements.current.get(index) ?? null,
    focused(index) {
      // A click focuses the item first: the roving stop follows at low
      // priority, so the switcher's re-render never lands in the click's frame
      // (a travel starts there).
      if (index !== chosen) startTransition(() => setChosen(index));
    },
    keyDown(index, event) {
      const action = switcherKeyAction(event, index, count);
      switch (action.kind) {
        case "move":
          event.preventDefault();
          moveTo(action.index);
          return null;
        case "typeahead": {
          const result = switcherTypeahead(labels, typeahead.current, action.char, performance.now(), index, locale);
          typeahead.current = result.typeahead;
          if (result.index === -1) return null;
          event.preventDefault();
          moveTo(result.index);
          return null;
        }
        case "activate":
          event.preventDefault();
          return "activate";
        case "menu":
          event.preventDefault();
          return "menu";
        case "none":
          return null;
      }
    },
  };
}
