import { useRef, type KeyboardEvent } from "react";

import { GameIconSvg } from "../icons/game/GameIcon";
import { gameIconDef, type GameIconsLoad } from "../icons/game/registry";
import type { GameIconCategory } from "../icons/game/types";
import { isAppShortcutChord } from "../primitive/toolbarModel";
import {
  ALL_ICONS,
  CATEGORY_FILTERS,
  moveCategoryFocus,
  type IconCategoryFilter,
  type IconPickerText,
} from "./iconPickerModel";

/** The icon each category tab wears. */
const CATEGORY_ICON: Readonly<Record<GameIconCategory, string>> = {
  roles: "crown",
  magic: "spell-book",
  creatures: "dragon",
  nature: "oak-leaf",
  objects: "key",
  play: "dice",
  craft: "cog",
  places: "castle",
  food: "cake-slice",
};

const ICON_SIZE = 18;

export interface CategoryTabsProps {
  load: GameIconsLoad;
  text: IconPickerText;
  category: IconCategoryFilter;
  /** How many icons each tab would show for the current search. */
  counts: Readonly<Record<IconCategoryFilter, number>>;
  /** Whether a search is active: the tabs then show and announce their match counts. */
  searching: boolean;
  /** The id of the panel the tabs control; the tab ids are built from it. */
  panelId: string;
  onCategoryChange(category: IconCategoryFilter): void;
  onHint(name: string): void;
  onClearHint(): void;
}

/** The id of the tab for `filter`, which the panel it controls points back to. */
export function categoryTabId(panelId: string, filter: IconCategoryFilter): string {
  return `${panelId}-tab-${filter}`;
}

/**
 * The category tabs: chips that wrap, each an icon of its category (the word All for the first).
 * Left, Right, Home and End move the focus and select at once; one tab is the tab stop.
 */
export function CategoryTabs({
  load,
  text,
  category,
  counts,
  searching,
  panelId,
  onCategoryChange,
  onHint,
  onClearHint,
}: CategoryTabsProps) {
  const listRef = useRef<HTMLDivElement>(null);
  const categoryDef = (filter: GameIconCategory) =>
    load.status === "ready" ? gameIconDef(load.icons, CATEGORY_ICON[filter]) : null;

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (isAppShortcutChord(event)) return;
    const next = moveCategoryFocus(category, event.key);
    if (next === null) return;
    event.preventDefault();
    onCategoryChange(next);
    listRef.current?.querySelector<HTMLElement>(`[data-value="${next}"]`)?.focus();
  }

  return (
    <div
      ref={listRef}
      role="tablist"
      aria-label={text.categoriesLabel}
      data-scope="icon-picker"
      data-part="categories"
      onKeyDown={onKeyDown}
      className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-categories"
    >
      {CATEGORY_FILTERS.map((filter) => {
        const name = filter === ALL_ICONS ? text.all : text.categories[filter];
        const selected = filter === category;
        const count = counts[filter];
        return (
          <button
            key={filter}
            type="button"
            role="tab"
            id={categoryTabId(panelId, filter)}
            aria-selected={selected}
            aria-controls={panelId}
            aria-label={searching ? text.categoryMatches(name, count) : name}
            tabIndex={selected ? 0 : -1}
            data-scope="icon-picker"
            data-part="category"
            data-value={filter}
            data-state={selected ? "open" : "closed"}
            data-empty={searching && count === 0 ? "" : undefined}
            onClick={() => onCategoryChange(filter)}
            onPointerEnter={() => onHint(name)}
            onPointerLeave={onClearHint}
            onFocus={() => onHint(name)}
            onBlur={onClearHint}
            className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-category"
          >
            {filter === ALL_ICONS ? (
              <span data-scope="icon-picker" data-part="category-label" aria-hidden="true"
                className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-category-label"
              >
                {text.all}
              </span>
            ) : (
              <GameIconSvg id={CATEGORY_ICON[filter]} def={categoryDef(filter)} size={ICON_SIZE} />
            )}
            {searching && (
              <span data-scope="icon-picker" data-part="category-count" aria-hidden="true"
                className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-category-count"
              >
                {count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}
