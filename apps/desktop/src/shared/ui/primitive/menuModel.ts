// The menu's entries and keyboard model (design-system 6.26, APG menu).
// Up and Down wrap; disabled items stay focusable (with `aria-disabled`), so
// navigation never skips them; typeahead is the select's (locale-aware,
// diacritic-insensitive, a repeated character cycles).

import type { ReactNode } from "react";

import { typeaheadStep, type Typeahead } from "../overlay/selectModel";

/** A command. The existing item contract; `kind` may be left out. */
export interface HubMenuItem {
  /** Optional touch shortcuts; desktop keeps the same action list. */
  quickActions?: readonly { id: string; label: string; icon: ReactNode; onSelect(): void | Promise<void> }[];
  kind?: "item";
  id: string;
  label: string;
  icon?: ReactNode;
  description?: string;
  /** Key names shown at the end, localized ("Ctrl", "Shift", "M"). */
  shortcut?: readonly string[];
  /** The ARIA form of the shortcut ("Control+M"); derived from `shortcut` when left out. */
  keyShortcuts?: string;
  tone?: "default" | "danger";
  disabled?: boolean;
  /** A promise keeps the menu open with the item busy until it settles. */
  onSelect(): void | Promise<void>;
}

export interface HubMenuCheckboxItem {
  kind: "checkbox";
  id: string;
  label: string;
  /** A second line under the label, such as an account's state. */
  description?: string;
  icon?: ReactNode;
  shortcut?: readonly string[];
  keyShortcuts?: string;
  checked: boolean;
  disabled?: boolean;
  onCheckedChange(checked: boolean): void;
}

/**
 * A slider that is one row of the menu (a volume): Up and Down move between
 * the rows as they always do, Left, Right, PageUp and PageDown move the value,
 * and dragging it sets it. `onValueChange` follows every step, so a value can
 * apply as it moves; `onValueCommit` comes once it settles. The menu stays
 * open through both.
 */
export interface HubMenuSliderItem {
  kind: "slider";
  id: string;
  label: string;
  icon?: ReactNode;
  value: number;
  min: number;
  max: number;
  step?: number;
  /** The value as words ("120%"), for the visible value and the screen reader. */
  format?(value: number): string;
  /** A line under the slider, such as why the last change did not hold. */
  description?: string;
  disabled?: boolean;
  onValueChange(value: number): void;
  onValueCommit?(value: number): void;
}

export interface HubMenuRadioGroup {
  kind: "radio-group";
  id: string;
  /** The group's accessible name (and visible group label when shown). */
  label: string;
  /** Keep the accessible name when the sheet title already supplies the visible context. */
  labelHidden?: boolean;
  value: string;
  items: readonly { value: string; label: string; description?: string; disabled?: boolean }[];
  onValueChange(value: string): void;
}

export interface HubMenuSubmenu {
  kind: "submenu";
  id: string;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
  items: readonly HubMenuEntry[];
}

export interface HubMenuGroup {
  kind: "group";
  id: string;
  /** Shown as the group label; also the group's accessible name. */
  label?: string;
  items: readonly HubMenuEntry[];
}

export interface HubMenuSeparator {
  kind: "separator";
  id: string;
}

export type HubMenuEntry =
  | HubMenuItem
  | HubMenuCheckboxItem
  | HubMenuSliderItem
  | HubMenuRadioGroup
  | HubMenuSubmenu
  | HubMenuGroup
  | HubMenuSeparator;

/** Display modifier names mapped to the UI Events key values `aria-keyshortcuts` needs. */
const ARIA_KEY_NAMES: Readonly<Record<string, string>> = {
  ctrl: "Control",
  control: "Control",
  strg: "Control",
  alt: "Alt",
  shift: "Shift",
  win: "Meta",
  meta: "Meta",
  cmd: "Meta",
};

/** `aria-keyshortcuts` for a displayed shortcut: canonical modifier names, `+` between keys. */
export function ariaKeyShortcuts(keys: readonly string[] | undefined): string | undefined {
  if (keys === undefined || keys.length === 0) return undefined;
  return keys.map((key) => ARIA_KEY_NAMES[key.toLowerCase()] ?? key).join("+");
}

/** One focusable row of a menu level, in DOM order. */
export interface MenuNavItem {
  /** The DOM id suffix of the row. */
  key: string;
  label: string;
  disabled: boolean;
}

/** The focusable rows of one menu level (group and radio-group rows inline, submenu contents excluded). */
export function menuNavItems(entries: readonly HubMenuEntry[]): MenuNavItem[] {
  const rows: MenuNavItem[] = [];
  for (const entry of entries) {
    switch (entry.kind) {
      case "separator":
        break;
      case "group":
        rows.push(...menuNavItems(entry.items));
        break;
      case "radio-group":
        for (const item of entry.items) {
          rows.push({ key: `${entry.id}:${item.value}`, label: item.label, disabled: item.disabled === true });
        }
        break;
      default:
        rows.push({ key: entry.id, label: entry.label, disabled: entry.disabled === true });
    }
  }
  return rows;
}

/** Whether any row of the level has an icon, so every row reserves the icon slot. */
export function menuHasIcons(entries: readonly HubMenuEntry[]): boolean {
  return entries.some((entry) => {
    if (entry.kind === "group") return menuHasIcons(entry.items);
    if (entry.kind === "separator" || entry.kind === "radio-group") return false;
    return entry.icon !== undefined;
  });
}

/** Up and Down wrap around; disabled rows stay reachable. */
export function wrapMenuIndex(count: number, current: number, direction: 1 | -1): number {
  if (count === 0) return -1;
  if (current < 0) return direction === 1 ? 0 : count - 1;
  return (current + direction + count) % count;
}

export function edgeMenuIndex(count: number, edge: "first" | "last"): number {
  if (count === 0) return -1;
  return edge === "first" ? 0 : count - 1;
}

export type MenuKeyAction =
  | { type: "focus"; index: number }
  | { type: "open-submenu" }
  | { type: "close-submenu" }
  | { type: "close-all" }
  | { type: "none" };

/**
 * A key inside one menu level. Enter and Space are the rows' own activation;
 * Escape goes through the layer stack; Tab closes the whole tree.
 */
export function menuKey(
  rows: readonly MenuNavItem[],
  key: { key: string; altKey: boolean; ctrlKey: boolean; metaKey: boolean },
  current: number,
  context: { submenu: boolean; onSubmenuTrigger: boolean; typeahead: Typeahead; now: number; collator: Intl.Collator },
): { action: MenuKeyAction; typeahead: Typeahead } {
  const keep = context.typeahead;
  switch (key.key) {
    case "ArrowDown":
      return { action: { type: "focus", index: wrapMenuIndex(rows.length, current, 1) }, typeahead: keep };
    case "ArrowUp":
      return { action: { type: "focus", index: wrapMenuIndex(rows.length, current, -1) }, typeahead: keep };
    case "Home":
      return { action: { type: "focus", index: edgeMenuIndex(rows.length, "first") }, typeahead: keep };
    case "End":
      return { action: { type: "focus", index: edgeMenuIndex(rows.length, "last") }, typeahead: keep };
    case "ArrowRight":
      return { action: context.onSubmenuTrigger ? { type: "open-submenu" } : { type: "none" }, typeahead: keep };
    case "ArrowLeft":
      return { action: context.submenu ? { type: "close-submenu" } : { type: "none" }, typeahead: keep };
    case "Tab":
      return { action: { type: "close-all" }, typeahead: keep };
  }
  if (key.key.length !== 1 || key.key === " " || key.ctrlKey || key.metaKey || key.altKey) {
    return { action: { type: "none" }, typeahead: keep };
  }
  // Typeahead reaches disabled rows too: they stay focusable.
  const step = typeaheadStep(
    rows.map((row) => ({ label: row.label })),
    context.typeahead,
    key.key,
    context.now,
    current,
    context.collator,
  );
  return {
    action: step.index >= 0 ? { type: "focus", index: step.index } : { type: "none" },
    typeahead: step.typeahead,
  };
}

/**
 * One root menu open at a time (decision 2026-10-03): a row's context menu and its More menu are two
 * instances of the same actions, so opening one closes the other, as opening any menu closes the
 * one before it. `claim` returns the release a menu calls when it closes.
 */
export function createMenuExclusivity(): { claim(close: () => void): () => void } {
  let active: (() => void) | null = null;
  return {
    claim(close) {
      const previous = active;
      active = close;
      if (previous !== null && previous !== close) previous();
      return () => {
        if (active === close) active = null;
      };
    },
  };
}

/** The app's one exclusivity, shared by every root menu. */
export const menuExclusivity = createMenuExclusivity();

/**
 * Whether a press on `target` belongs to an open root menu rather than dismissing it: a menu
 * button's own trigger toggles it, while a context menu's opener (the row it was opened on) is
 * outside like everything else, so a click on the row closes it.
 */
export function rootMenuOwnsPress(
  kind: "menu" | "context-menu",
  trigger: HTMLElement | null,
  target: Node,
): boolean {
  return kind === "menu" && trigger !== null && trigger.contains(target);
}
