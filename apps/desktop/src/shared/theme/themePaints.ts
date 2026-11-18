// Writes a data theme over a look's own tokens. The look class still supplies
// every token; a theme's entries are inline custom properties on `<html>`, so
// they win without a stylesheet, exactly the path the deleted
// `writeTerminalColors` used. Values are already canonical (themeData.ts).
//
// The whole contract is cleared on every write: a look switch, a preview
// cancel and an app restart all pass through here, so no value from a previous
// theme can survive. `--hub-dpr` and the structural tokens outside the colour
// contract are never touched except by the theme's own `structure` choices.

import { COLOUR_TOKEN_NAMES } from "./colourContract";
import type { ThemeFile, ThemeStructure } from "./themeData";
import type { LookId } from "./experiences";

const STRUCTURE_PROPERTIES: Readonly<Record<NonNullable<ThemeStructure["radius"]>, Readonly<Record<string, string>>>> = {
  square: {
    "--hub-radius-control": "0px",
    "--hub-radius-panel": "0px",
    "--hub-radius-badge": "0px",
    "--hub-radius-pill": "0px",
  },
  soft: {
    "--hub-radius-control": "14px",
    "--hub-radius-panel": "22px",
    "--hub-radius-badge": "999px",
    "--hub-radius-pill": "999px",
  },
};

const STRUCTURE_TYPE: Readonly<Record<NonNullable<ThemeStructure["type"]>, string>> = {
  system: '"Segoe UI Variable Display", "Segoe UI", "Inter", system-ui, sans-serif',
  mono: '"Fira Code", "Cascadia Mono", Consolas, monospace',
};

const STRUCTURE_PROPERTY_NAMES = new Set([
  ...Object.values(STRUCTURE_PROPERTIES).flatMap((values) => Object.keys(values)),
  "--hub-font-display",
  "--hub-font-ui",
  "--hub-font-label",
  "--hub-font-brand",
]);

const COLOUR_PROPERTY_NAMES = COLOUR_TOKEN_NAMES.filter((name) => name !== "color-scheme");

export function isThemeOnLook(theme: Pick<ThemeFile, "base" | "scheme">, look: LookId): boolean {
  return `${theme.base}-${theme.scheme}` === look;
}

export function writeThemeOverrides(
  style: { removeProperty(name: string): void; setProperty(name: string, value: string): void },
  theme: ThemeFile | null,
  look: LookId,
): void {
  for (const name of COLOUR_PROPERTY_NAMES) style.removeProperty(name);
  for (const name of STRUCTURE_PROPERTY_NAMES) style.removeProperty(name);
  if (theme === null || !isThemeOnLook(theme, look)) return;
  for (const [name, value] of Object.entries(theme.colours)) {
    if (name !== "color-scheme") style.setProperty(name, value);
  }
  applyStructure(style, theme.structure);
}

function applyStructure(
  style: { setProperty(name: string, value: string): void },
  structure: ThemeStructure | undefined,
): void {
  if (structure === undefined) return;
  const radius = structure.radius === undefined ? undefined : STRUCTURE_PROPERTIES[structure.radius];
  if (radius !== undefined) {
    for (const [name, value] of Object.entries(radius)) style.setProperty(name, value);
  }
  if (structure.type !== undefined) {
    const font = STRUCTURE_TYPE[structure.type];
    for (const name of ["--hub-font-display", "--hub-font-ui", "--hub-font-label", "--hub-font-brand"]) {
      style.setProperty(name, font);
    }
  }
}
