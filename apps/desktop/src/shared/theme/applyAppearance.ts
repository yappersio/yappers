// Puts an appearance document on `<html>` (design-system 2.1): one `hub-exp-*`
// and one `hub-look-*` class, the effective `data-hub-*` attributes,
// `color-scheme` and `--hub-dpr`. The attributes always carry effective
// values: `system` motion is resolved, reduced transparency and forced
// colours force `solid` material, reduced transparency caps ambient at
// `low`, and reduced motion turns portals and ambient off. The stored
// document keeps the user's choices unchanged.
//
// `public/boot-appearance.js` applies the same result before first paint;
// `bootParity.test.ts` keeps the two implementations identical.

import { createStore } from "zustand/vanilla";

import type {
  AppearanceAmbient,
  AppearanceDensity,
  AppearanceDocument,
  AppearanceMaterial,
  AppearancePortals,
  AppearanceRelayLabels,
} from "../../state/appearance/appearanceSchema";
import { appearanceStore, currentDocument } from "../../state/appearance/appearanceStore";
import { resolveLook } from "../../state/appearance/resolveLook";
import { writeTerminalColors, type TerminalColors } from "../../state/appearance/terminalColors";
import { LOOKS, type ExperienceId, type LookId, type Scheme } from "./experiences";

/** What the platform reports; read from media queries. */
export interface AppearanceEnv {
  prefersDark: boolean;
  reducedMotion: boolean;
  reducedTransparency: boolean;
  forcedColors: boolean;
  dpr: number;
}

export interface EffectiveAppearance {
  terminalColors: TerminalColors;
  look: LookId;
  experience: ExperienceId;
  scheme: Scheme;
  material: AppearanceMaterial;
  motion: "full" | "reduced";
  portals: AppearancePortals;
  ambient: AppearanceAmbient;
  density: AppearanceDensity;
  relayLabels: AppearanceRelayLabels;
  dpr: number;
}

export const DEFAULT_ENV: AppearanceEnv = {
  prefersDark: false,
  reducedMotion: false,
  reducedTransparency: false,
  forcedColors: false,
  dpr: 1,
};

export const MEDIA_QUERIES = {
  dark: "(prefers-color-scheme: dark)",
  reducedMotion: "(prefers-reduced-motion: reduce)",
  reducedTransparency: "(prefers-reduced-transparency: reduce)",
  forcedColors: "(forced-colors: active)",
} as const;

export function readAppearanceEnv(win: Window): AppearanceEnv {
  const matches = (query: string) => {
    try {
      return win.matchMedia(query).matches;
    } catch {
      return false;
    }
  };
  const dpr = win.devicePixelRatio;
  return {
    prefersDark: matches(MEDIA_QUERIES.dark),
    reducedMotion: matches(MEDIA_QUERIES.reducedMotion),
    reducedTransparency: matches(MEDIA_QUERIES.reducedTransparency),
    forcedColors: matches(MEDIA_QUERIES.forcedColors),
    dpr: Number.isFinite(dpr) && dpr > 0 ? dpr : 1,
  };
}

export function resolveEffective(document: AppearanceDocument, env: AppearanceEnv): EffectiveAppearance {
  const look = resolveLook(document.selection, env.prefersDark);
  const info = LOOKS[look];
  const motion =
    document.motion === "system" ? (env.reducedMotion ? "reduced" : "full") : document.motion;
  const material =
    env.reducedTransparency || env.forcedColors ? "solid" : document.material;
  let ambient = document.ambient;
  if (motion === "reduced") ambient = "off";
  else if (env.reducedTransparency && ambient === "on") ambient = "low";
  return {
    look,
    terminalColors: document.terminalColors,
    experience: info.experience,
    scheme: info.scheme,
    material,
    motion,
    portals: motion === "reduced" ? "off" : document.portals,
    ambient,
    density: document.density,
    relayLabels: document.relayLabels,
    dpr: env.dpr,
  };
}

export function effectiveEqual(a: EffectiveAppearance, b: EffectiveAppearance): boolean {
  return (
    a.look === b.look &&
    a.material === b.material &&
    a.motion === b.motion &&
    a.portals === b.portals &&
    a.ambient === b.ambient &&
    a.density === b.density &&
    a.dpr === b.dpr &&
    a.relayLabels === b.relayLabels &&
    a.terminalColors.ink === b.terminalColors.ink &&
    a.terminalColors.paper === b.terminalColors.paper
  );
}

/** Writes an already resolved appearance onto `root`. */
export function writeEffective(effective: EffectiveAppearance, root: HTMLElement): void {
  const classes = root.classList;
  for (const name of Array.from(classes)) {
    if (name.startsWith("hub-exp-") || name.startsWith("hub-look-")) classes.remove(name);
  }
  classes.add(`hub-exp-${effective.experience}`, `hub-look-${effective.look}`);
  root.dataset.hubScheme = effective.scheme;
  root.dataset.hubMaterial = effective.material;
  root.dataset.hubMotion = effective.motion;
  root.dataset.hubPortals = effective.portals;
  root.dataset.hubAmbient = effective.ambient;
  root.dataset.hubDensity = effective.density;
  root.style.colorScheme = effective.scheme;
  root.style.setProperty("--hub-dpr", String(effective.dpr));
  writeTerminalColors(effective.terminalColors, root.style);
  root.style.backgroundColor = effective.look === "terminal-dark" ? effective.terminalColors.ink : "";
}

export interface AppliedAppearanceState {
  /** What `<html>` shows right now. */
  effective: EffectiveAppearance;
  /** The environment it was resolved against. */
  env: AppearanceEnv;
}

/**
 * The appearance on screen, starting from what the boot script applied.
 * Decor slots read the experience from here, so a switch that changes the
 * classes inside `flushSync` re-renders the new pack's decor in that frame.
 */
export const appliedAppearanceStore = createStore<AppliedAppearanceState>()(() => {
  const env = typeof window === "undefined" ? DEFAULT_ENV : readAppearanceEnv(window);
  return { effective: resolveEffective(currentDocument(appearanceStore.getState()), env), env };
});

/**
 * Resolves `document` against `env` and applies it to `root` (by default the
 * document element, whose applied state decor slots follow).
 */
export function applyAppearanceToDocument(
  document: AppearanceDocument,
  env: AppearanceEnv,
  root?: HTMLElement,
): EffectiveAppearance {
  const effective = resolveEffective(document, env);
  const target = root ?? window.document.documentElement;
  writeEffective(effective, target);
  if (target === target.ownerDocument.documentElement) {
    appliedAppearanceStore.setState({ effective, env });
  }
  return effective;
}
