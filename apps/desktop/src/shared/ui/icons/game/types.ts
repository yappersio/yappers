// The fantasy icon library (T11): ~250 game-icons.net icons (CC BY 3.0) for role badges, Space
// icons and other small emblems. The artwork is generated (`icons.ts`, loaded lazily through
// `registry.ts`, so it stays out of the main bundle); the authors are generated too
// (`credits.ts`, cheap to import). Both come from `curated.json` through
// `scripts/build-game-icons.mjs`. Only the types and the category list are written by hand.

/**
 * The categories, in the order the picker lists them. `curated.json` lists the same ids;
 * `icons.test.ts` keeps the two in step.
 */
export const GAME_ICON_CATEGORIES = [
  "roles",
  "magic",
  "creatures",
  "nature",
  "objects",
  "play",
  "craft",
  "places",
  "food",
] as const;

export type GameIconCategory = (typeof GAME_ICON_CATEGORIES)[number];

/** One icon of the library. */
export interface GameIconDef {
  /** The `d` of each foreground path in paint order, in a 512 x 512 box: the artist's own data. */
  readonly paths: readonly string[];
  /** The English display name ("Queen crown"). */
  readonly name: string;
  readonly category: GameIconCategory;
  /** Extra search words, lowercase ASCII: English synonyms, then Turkish without diacritics. */
  readonly tags: readonly string[];
  /** The artist's name, as credited in About (see `credits.ts`). */
  readonly author: string;
  /**
   * The box the paths are drawn in, when it is not "0 0 512 512": a drawing that sits far off
   * centre or fills much less of its box than the rest is framed so every icon has the same
   * optical size and centre (curated.json's `frame`).
   */
  readonly viewBox?: string;
}

/** Every icon by its kebab-case id, in the order of `curated.json`. */
export type GameIconRegistry = Readonly<Record<string, GameIconDef>>;

/** An artist of the library, for the About credits. */
export interface GameIconAuthor {
  readonly name: string;
  /** How many icons of the library they drew. */
  readonly count: number;
}
