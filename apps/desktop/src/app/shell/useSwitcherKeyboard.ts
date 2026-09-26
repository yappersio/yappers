// The switcher's keyboard model (design-system 9.5): one roving tab stop.
// The arrows of both axes move it, wrapping, because a skin lays the items
// out as a row, a column or an arc and the shell never branches on the
// experience; Home and End jump to the ends, Enter or Space activates,
// Shift+F10 and the ContextMenu key open the item's menu, and printable
// characters run a locale-aware typeahead over the item names (the select's
// model, so both behave alike). Skins never handle keys themselves: the host
// builds each item's bindings from this.
//
// Items a skin could not fit are hidden: the keys skip them, and the "More"
// item (index `labels.length`) joins the stops at the end while any is
// hidden, opening the menu of the hidden items.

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

/** The roving stops in order: every shown item, then "More" (`count`) while any item is hidden (pure). */
export function switcherStops(count: number, hidden: ReadonlySet<number>): number[] {
  const stops: number[] = [];
  for (let index = 0; index < count; index += 1) if (!hidden.has(index)) stops.push(index);
  if (hidden.size > 0) stops.push(count);
  return stops;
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
 * stop starts (the current Space, else the first item); `hidden` are the
 * items the skin could not fit, reached through "More" (`labels.length`).
 */
export function useSwitcherKeyboard(
  labels: readonly string[],
  initialIndex: number,
  locale: string,
  hidden: ReadonlySet<number>,
): SwitcherKeyboard {
  const [chosen, setChosen] = useState<number | null>(null);
  const elements = useRef(new Map<number, HTMLElement>());
  const typeahead = useRef<Typeahead>(EMPTY_TYPEAHEAD);
  const count = labels.length;
  const stops = switcherStops(count, hidden);
  const wanted = chosen ?? initialIndex;
  const focusIndex = stops.includes(wanted) ? wanted : (stops.find((stop) => stop >= wanted) ?? stops[0] ?? 0);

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
      const position = Math.max(stops.indexOf(index), 0);
      const action = switcherKeyAction(event, position, stops.length);
      switch (action.kind) {
        case "move":
          event.preventDefault();
          moveTo(stops[action.index] ?? index);
          return null;
        case "typeahead": {
          // Over the shown items only; "More" has no name to type.
          const shown = stops.filter((stop) => stop < count);
          const from = Math.max(shown.indexOf(index), 0);
          const result = switcherTypeahead(
            shown.map((stop) => labels[stop] ?? ""),
            typeahead.current,
            action.char,
            performance.now(),
            from,
            locale,
          );
          typeahead.current = result.typeahead;
          if (result.index === -1) return null;
          event.preventDefault();
          moveTo(shown[result.index] ?? index);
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
