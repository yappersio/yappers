// Catalog of the icon picker (T11, shared/ui/iconPicker): the words around the fantasy icon
// library. The icons' own names and search words are the library's (English, with Turkish
// search words), not catalog entries.

export const iconPickerMessages = {
  label: "Icons",
  searchLabel: "Search icons",
  searchPlaceholder: "Search by name or keyword",
  clearSearch: "Clear search",
  categoriesLabel: "Icon categories",
  all: "All",
  none: "No icon",
  /** The category tabs' names, also shown while a tab is hovered or focused. */
  categories: {
    roles: "Roles and ranks",
    magic: "Magic",
    creatures: "Creatures",
    nature: "Nature",
    objects: "Objects",
    play: "Music and play",
    craft: "Craft and tech",
    places: "Places",
    food: "Food and fun",
  },
  resultCount: (count: number) => (count === 1 ? "1 icon" : `${count} icons`),
  /** A category tab while a search is active: its name and how many matches it holds. */
  categoryMatches: (name: string, count: number) =>
    count === 1 ? `${name}, 1 match` : `${name}, ${count} matches`,
  empty: "No icons match. Try another word or another category.",
  loading: "Loading icons",
  failed: "The icons could not be loaded.",
} as const;
