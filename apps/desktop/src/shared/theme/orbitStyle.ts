// The orbit's seven galaxy families. Keeping the look mapping here lets feature code style the
// Devices map without branching on a look id.

export type OrbitStyle = "relay" | "terminal" | "night" | "lens" | "sky" | "horizon" | "pixel";

/** The one animation flag every backdrop reads: reduced motion freezes sweep, rain, clouds and waves. */
export function orbitMotion(reducedMotion: boolean): 0 | 1 {
  return reducedMotion ? 0 : 1;
}

/** Every look id maps to one family; the light/dark suffix never changes the galaxy. */
export function orbitStyleFor(look: string): OrbitStyle {
  const family = look.replace(/-(?:light|dark)$/u, "");
  switch (family) {
    case "relay": return "relay";
    case "terminal": return "terminal";
    case "night": return "night";
    case "lens": return "lens";
    case "sky": return "sky";
    case "horizon": return "horizon";
    case "pixel": return "pixel";
    default: return "sky";
  }
}
