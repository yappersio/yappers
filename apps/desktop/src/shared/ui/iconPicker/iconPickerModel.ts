// The icon picker's pure model (T11): what a search matches and in which order, the category
// filter and its counts, which option holds the roving tab stop, and where the arrow keys move
// in the grid. The view (IconPicker.tsx) only renders and moves focus.

import type { MessageCatalog } from "../../../i18n/types";
import type { IconDisplayNames } from "../icons/game/displayName";
import {
  GAME_ICON_CATEGORIES,
  type GameIconCategory,
  type GameIconDef,
  type GameIconRegistry,
} from "../icons/game/types";
import { tabsMoveFocus } from "../primitive/tabsModel";

/** The picker's words (the `iconPicker` catalog namespace). */
export type IconPickerText = MessageCatalog["iconPicker"];

/** The tab in front of the categories: every icon. */
export const ALL_ICONS = "all";

export type IconCategoryFilter = typeof ALL_ICONS | GameIconCategory;

/** The category tabs, in order. */
export const CATEGORY_FILTERS: readonly IconCategoryFilter[] = [
  ALL_ICONS,
  ...GAME_ICON_CATEGORIES,
];

const CATEGORY_TABS = CATEGORY_FILTERS.map((id) => ({ id }));

/** The tab a key moves the focus to from tab `current` (arrows, Home, End; wraps), or null. */
export function moveCategoryFocus(
  current: IconCategoryFilter,
  key: string,
): IconCategoryFilter | null {
  return tabsMoveFocus(CATEGORY_TABS, current, key) as IconCategoryFilter | null;
}

export interface IconEntry {
  readonly id: string;
  readonly def: GameIconDef;
}

/**
 * Lowercase, without diacritics, the Turkish dotless i folded to i: a word typed on a Turkish
 * keyboard (kilic with the dotless i and the c with cedilla) and the ASCII search word are one.
 */
export function foldSearchText(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replaceAll("\u0131", "i");
}

interface IndexedEntry extends IconEntry {
  /** The display name and the id's words, folded. */
  readonly names: readonly string[];
}

const indexes = new WeakMap<GameIconRegistry, readonly IndexedEntry[]>();
const localizedIndexes = new WeakMap<
  GameIconRegistry,
  WeakMap<IconDisplayNames, readonly IndexedEntry[]>
>();

function indexOf(icons: GameIconRegistry, names?: IconDisplayNames): readonly IndexedEntry[] {
  if (names !== undefined) {
    let byNames = localizedIndexes.get(icons);
    if (byNames === undefined) {
      byNames = new WeakMap();
      localizedIndexes.set(icons, byNames);
    }
    let localized = byNames.get(names);
    if (localized === undefined) {
      localized = indexOf(icons).map((entry) => ({
        ...entry,
        names: names[entry.id] === undefined
          ? entry.names
          : [...entry.names, foldSearchText(names[entry.id])],
      }));
      byNames.set(names, localized);
    }
    return localized;
  }
  let index = indexes.get(icons);
  if (index === undefined) {
    index = Object.entries(icons).map(([id, def]) => ({
      id,
      def,
      names: [foldSearchText(def.name), id.replaceAll("-", " ")],
    }));
    indexes.set(icons, index);
  }
  return index;
}

/** How well one query word matches an icon: lower is better, -1 is no match. */
function wordRank(entry: IndexedEntry, word: string): number {
  const { names, def } = entry;
  if (names.some((name) => name === word)) return 0;
  if (names.some((name) => name.split(" ").some((part) => part.startsWith(word)))) return 1;
  if (def.tags.includes(word)) return 2;
  if (names.some((name) => name.includes(word))) return 3;
  if (def.tags.some((tag) => tag.startsWith(word))) return 4;
  if (def.tags.some((tag) => tag.includes(word))) return 5;
  return -1;
}

/**
 * The icons that match every word of `query` in their name, id or search words, best match
 * first: the whole name, a name word that starts with it, a search word equal to it, part of a
 * name, then the start of, and part of, a search word. Equal matches keep library order, and an
 * empty query matches every icon in library order.
 */
export function searchGameIcons(
  icons: GameIconRegistry,
  query: string,
  names?: IconDisplayNames,
): readonly IconEntry[] {
  const index = indexOf(icons, names);
  const words = foldSearchText(query).split(/\s+/u).filter((word) => word !== "");
  if (words.length === 0) return index;
  const hits: { entry: IndexedEntry; score: number; position: number }[] = [];
  index.forEach((entry, position) => {
    let score = 0;
    for (const word of words) {
      const rank = wordRank(entry, word);
      if (rank === -1) return;
      score += rank;
    }
    hits.push({ entry, score, position });
  });
  hits.sort((a, b) => a.score - b.score || a.position - b.position);
  return hits.map((hit) => hit.entry);
}

export function filterByCategory(
  entries: readonly IconEntry[],
  category: IconCategoryFilter,
): readonly IconEntry[] {
  if (category === ALL_ICONS) return entries;
  return entries.filter((entry) => entry.def.category === category);
}

/** How many of `entries` each tab would show. */
export function countByCategory(entries: readonly IconEntry[]): Record<IconCategoryFilter, number> {
  const counts = Object.fromEntries(CATEGORY_FILTERS.map((filter) => [filter, 0])) as Record<
    IconCategoryFilter,
    number
  >;
  counts[ALL_ICONS] = entries.length;
  for (const entry of entries) counts[entry.def.category] += 1;
  return counts;
}

/**
 * The option that holds the grid's roving tab stop: the one the user moved it to if it is still
 * shown, else the chosen icon if shown, else the first. `undefined` when nothing is shown.
 */
export function resolveActiveIcon(
  shown: readonly string[],
  requested: string | undefined,
  chosen: string | null,
): string | undefined {
  if (requested !== undefined && shown.includes(requested)) return requested;
  if (chosen !== null && shown.includes(chosen)) return chosen;
  return shown[0];
}

export interface GridShape {
  /** How many cells the grid holds. */
  readonly count: number;
  /** How many cells fit in a row. */
  readonly columns: number;
  /** How many rows PageUp and PageDown travel. */
  readonly pageRows: number;
}

/**
 * The cell a key moves the focus to in a grid of `shape.count` cells laid out `shape.columns`
 * wide, from cell `index`; `null` when the key is not a grid key. Arrows stop at the edges. Down
 * from a row above a shorter last row lands on the last cell. Home and End go to the row's ends;
 * with `wholeGrid` (Ctrl) to the first and last cell.
 */
export function gridMove(
  index: number,
  key: string,
  shape: GridShape,
  wholeGrid = false,
): number | null {
  if (shape.count === 0) return null;
  const last = shape.count - 1;
  const columns = Math.max(1, shape.columns);
  const at = Math.min(Math.max(index, 0), last);
  const rowStart = at - (at % columns);
  switch (key) {
    case "ArrowLeft":
      return Math.max(at - 1, 0);
    case "ArrowRight":
      return Math.min(at + 1, last);
    case "ArrowUp":
      return at - columns >= 0 ? at - columns : at;
    case "ArrowDown":
      if (at + columns <= last) return at + columns;
      return Math.floor(at / columns) < Math.floor(last / columns) ? last : at;
    case "Home":
      return wholeGrid ? 0 : rowStart;
    case "End":
      return wholeGrid ? last : Math.min(rowStart + columns - 1, last);
    case "PageUp":
      return Math.max(at - columns * shape.pageRows, 0);
    case "PageDown":
      return Math.min(at + columns * shape.pageRows, last);
    default:
      return null;
  }
}
