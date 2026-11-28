// The orbit's seven galaxy families. A pack declares its family in `meta.ts`; feature code reads
// the family for the current look and never names a look id.

export const ORBIT_FAMILY = {
  relay: "relay",
  terminal: "terminal",
  night: "night",
  lens: "lens",
  sky: "sky",
  horizon: "horizon",
  pixel: "pixel",
} as const;

export type OrbitFamily = (typeof ORBIT_FAMILY)[keyof typeof ORBIT_FAMILY];

/** The one animation flag every backdrop reads: reduced motion freezes sweep, rain, clouds and waves. */
export function orbitMotion(reducedMotion: boolean): 0 | 1 {
  return reducedMotion ? 0 : 1;
}
