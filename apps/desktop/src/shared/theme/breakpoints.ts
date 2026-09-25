// Breakpoints (design-system 3.2) are TypeScript constants and container
// queries, never custom properties. Widths are the window's CSS width.

export type WidthClass = "compact" | "narrow" | "standard" | "wide" | "full" | "ultra";

/** The lower bound of each width class. */
export const BREAKPOINTS: Readonly<Record<WidthClass, number>> = {
  compact: 0,
  narrow: 900,
  standard: 1024,
  wide: 1280,
  full: 1440,
  ultra: 1920,
};

/** Windows shorter than this are `short`. */
export const SHORT_HEIGHT = 700;

/**
 * Lists animate insertions (`layout="position"` on followers) up to this many
 * rows, the same threshold at which they start windowing (design-system 5.2).
 */
export const LIST_ANIMATE_MAX = 150;

export function widthClass(width: number): WidthClass {
  if (width >= BREAKPOINTS.ultra) return "ultra";
  if (width >= BREAKPOINTS.full) return "full";
  if (width >= BREAKPOINTS.wide) return "wide";
  if (width >= BREAKPOINTS.standard) return "standard";
  if (width >= BREAKPOINTS.narrow) return "narrow";
  return "compact";
}

export function isShort(height: number): boolean {
  return height < SHORT_HEIGHT;
}
