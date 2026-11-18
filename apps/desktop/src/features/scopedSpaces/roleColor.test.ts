import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { BUILT_IN_THEMES } from "../../shared/theme/builtInThemes";
import { contrastRatio, parseColor, parseLookTokens } from "../../shared/theme/contrastPairs";
import { LOOK_IDS, LOOKS, type LookId } from "../../shared/theme/experiences";

import {
  ROLE_COLOR_PALETTE,
  ROLE_TEXT_CONTRAST,
  ROLE_TEXT_SURFACES,
  parseRoleColorText,
  readRoleColorDraft,
  readableRoleColor,
  roleColorCss,
  roleColorText,
  roleSurfacesForTheme,
} from "./roleColor";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

function lookTokens(look: LookId): Record<string, string> {
  const url = new URL(`../../styles/tokens/looks/${look}.css`, import.meta.url);
  return parseLookTokens(readFileSync(url, "utf8"));
}

function rgba(css: string) {
  const color = parseColor(css);
  if (color === null) throw new Error(css);
  return color;
}

/** The lowest contrast `css` reaches on any of the look's text surfaces. */
function worstContrast(css: string, look: LookId): number {
  return Math.min(
    ...ROLE_TEXT_SURFACES[look].map((surface) => contrastRatio(rgba(css), rgba(surface))),
  );
}

/** A deterministic spread of colours, so a failure names the same colour on every run. */
function colors(count: number): number[] {
  let seed = 0x2545f491;
  return Array.from({ length: count }, () => {
    seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
    return seed & 0xffffff;
  });
}

function hue(css: string): number {
  const { r, g, b } = rgba(css);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  if (max === min) return 0;
  const delta = max - min;
  const h =
    max === r ? ((g - b) / delta) % 6 : max === g ? (b - r) / delta + 2 : (r - g) / delta + 4;
  return (h * 60 + 360) % 360;
}

describe("the hex text", () => {
  it("writes a colour for CSS and for the field", () => {
    expect(roleColorCss(0x3498db)).toBe("#3498db");
    expect(roleColorCss(0x0000ff)).toBe("#0000ff");
    expect(roleColorCss(0)).toBe("#000000");
    expect(roleColorText(0x3498db)).toBe("#3498DB");
  });

  it("reads #RRGGBB and #RGB, the hash optional, any case, whitespace ignored", () => {
    expect(parseRoleColorText("#3498DB")).toBe(0x3498db);
    expect(parseRoleColorText("3498db")).toBe(0x3498db);
    expect(parseRoleColorText("  #3498Db  ")).toBe(0x3498db);
    expect(parseRoleColorText("#f80")).toBe(0xff8800);
    expect(parseRoleColorText("#000")).toBe(0);
    expect(parseRoleColorText("#ffffff")).toBe(0xffffff);
  });

  it("reads nothing else", () => {
    for (const text of ["", "#", "#12", "#12345", "#1234567", "#ggg", "0x3498db", "3498db!", "rgb(1,2,3)"]) {
      expect(parseRoleColorText(text), text).toBeNull();
    }
  });

  it("tells no colour from a colour from text that is neither", () => {
    expect(readRoleColorDraft("")).toEqual({ kind: "none" });
    expect(readRoleColorDraft("  ")).toEqual({ kind: "none" });
    expect(readRoleColorDraft("#")).toEqual({ kind: "none" });
    expect(readRoleColorDraft("#3498db")).toEqual({ kind: "color", color: 0x3498db });
    expect(readRoleColorDraft("#000000")).toEqual({ kind: "color", color: 0 });
    expect(readRoleColorDraft("#34")).toEqual({ kind: "invalid" });
    expect(readRoleColorDraft("blue")).toEqual({ kind: "invalid" });
  });
});

describe("the palette", () => {
  it("holds sixteen distinct colours, each a valid role colour, and none of them plain white or black", () => {
    expect(ROLE_COLOR_PALETTE).toHaveLength(16);
    expect(new Set(ROLE_COLOR_PALETTE.map((swatch) => swatch.color)).size).toBe(16);
    expect(new Set(ROLE_COLOR_PALETTE.map((swatch) => swatch.id)).size).toBe(16);
    for (const { color } of ROLE_COLOR_PALETTE) {
      expect(Number.isInteger(color) && color > 0 && color < 0xffffff).toBe(true);
    }
  });

  it("names every swatch in English and in Turkish", () => {
    for (const { id } of ROLE_COLOR_PALETTE) {
      expect(enCatalog.roleLooks.colorName(id), id).not.toBe(enCatalog.roleLooks.colorName("nope"));
      expect(trCatalog.roleLooks.colorName(id), id).not.toBe(trCatalog.roleLooks.colorName("nope"));
    }
  });
});

describe("the surfaces a name is drawn on", () => {
  for (const look of LOOK_IDS) {
    it(`${look} lists the reading, aside, nav and overlay surfaces its token file holds`, () => {
      const tokens = lookTokens(look);
      const fromFile: string[] = [];
      for (const name of [
        "surface-reading-solid",
        "surface-aside-solid",
        "surface-nav-solid",
        "surface-overlay-solid",
      ]) {
        expect(tokens[name], name).toBeDefined();
        const color = parseColor(tokens[name], tokens)!;
        fromFile.push(`${color.r},${color.g},${color.b}`);
      }
      expect([...new Set(fromFile)].sort()).toEqual(
        [...new Set(ROLE_TEXT_SURFACES[look].map(value => {
          const color = parseColor(value)!; return `${color.r},${color.g},${color.b}`;
        }))].sort(),
      );
    });
  }

  it("keeps every surface of a look on one side, so one direction always fixes a colour", () => {
    for (const look of LOOK_IDS) {
      const dark = LOOKS[look].scheme === "dark";
      for (const surface of ROLE_TEXT_SURFACES[look]) {
        const against = contrastRatio(rgba(dark ? "#ffffff" : "#000000"), rgba(surface));
        expect(against, `${look} ${surface}`).toBeGreaterThan(ROLE_TEXT_CONTRAST);
      }
    }
  });
});

describe("readableRoleColor", () => {
  it("reads custom and inverted built-in themes without changing an already readable role colour", () => {
    for (const { theme } of BUILT_IN_THEMES) {
      const backgrounds = roleSurfacesForTheme("terminal-dark", theme)!;
      for (const color of [0x3498db, 0x000000, 0xffffff, ...colors(30)]) {
        const css = readableRoleColor(color, "terminal-dark", backgrounds);
        for (const background of backgrounds) {
          expect(contrastRatio(rgba(css), rgba(background))).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
    expect(readableRoleColor(0x3498db, "terminal-dark", ["#000000"]))
      .toBe("#3498db");
  });

  it("falls back to the base surfaces when a theme's surface is a var", () => {
    const base = BUILT_IN_THEMES[0].theme;
    const surfaces = roleSurfacesForTheme("terminal-dark", {
      ...base,
      colours: { ...base.colours, "--hub-surface-reading-solid": "var(--hub-bg-window)" },
    });
    expect(surfaces?.[0]).toBe("#000000");
  });
  it("makes every palette colour readable in every look", () => {
    for (const look of LOOK_IDS) {
      for (const { id, color } of ROLE_COLOR_PALETTE) {
        const css = readableRoleColor(color, look);
        expect(worstContrast(css, look), `${id} in ${look}`).toBeGreaterThanOrEqual(ROLE_TEXT_CONTRAST);
      }
    }
  });

  it("makes any colour readable in every look, including the extremes", () => {
    const spread = [0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0x808080, ...colors(120)];
    for (const look of LOOK_IDS) {
      for (const color of spread) {
        const css = readableRoleColor(color, look);
        expect(worstContrast(css, look), `${roleColorCss(color)} in ${look}`).toBeGreaterThanOrEqual(
          ROLE_TEXT_CONTRAST,
        );
      }
    }
  });

  it("leaves a colour that already reads exactly as chosen", () => {
    // A light blue on the dark looks, a deep blue on the light ones.
    expect(readableRoleColor(0x9ec5ff, "sky-dark")).toBe("#9ec5ff");
    expect(readableRoleColor(0x9ec5ff, "night-dark")).toBe("#9ec5ff");
    expect(readableRoleColor(0x1d3f8a, "sky-light")).toBe("#1d3f8a");
    expect(readableRoleColor(0x1d3f8a, "lens-light")).toBe("#1d3f8a");
    for (const look of LOOK_IDS) {
      const dark = LOOKS[look].scheme === "dark";
      expect(readableRoleColor(dark ? 0xffffff : 0x000000, look)).toBe(dark ? "#ffffff" : "#000000");
    }
  });

  it("moves a colour that does not read toward white on a dark look and toward black on a light one", () => {
    const lightness = (css: string) => {
      const { r, g, b } = rgba(css);
      return (r + g + b) / 3;
    };
    for (const color of [0x206694, 0x71368a, 0x992d22, 0x11806a, 0x000000]) {
      for (const look of LOOK_IDS.filter((id) => LOOKS[id].scheme === "dark")) {
        expect(lightness(readableRoleColor(color, look))).toBeGreaterThanOrEqual(lightness(roleColorCss(color)));
      }
    }
    for (const color of [0xf1c40f, 0x2ecc71, 0xe67e22, 0xffffff]) {
      for (const look of LOOK_IDS.filter((id) => LOOKS[id].scheme === "light")) {
        expect(lightness(readableRoleColor(color, look))).toBeLessThanOrEqual(lightness(roleColorCss(color)));
      }
    }
  });

  it("keeps the hue of a colour it moves", () => {
    for (const color of [0x206694, 0x992d22, 0x71368a, 0xf1c40f, 0x2ecc71]) {
      const original = hue(roleColorCss(color));
      for (const look of ["sky-dark", "relay-dark", "sky-light", "pixel-light"] as const) {
        const moved = hue(readableRoleColor(color, look));
        const gap = Math.abs(moved - original);
        expect(Math.min(gap, 360 - gap), `${roleColorCss(color)} in ${look}`).toBeLessThan(4);
      }
    }
  });

  it("moves a colour no further than it must: it lands just above the target", () => {
    for (const look of ["sky-dark", "relay-dark", "sky-light", "pixel-light"] as const) {
      for (const color of [0x206694, 0x992d22, 0xf1c40f]) {
        const contrast = worstContrast(readableRoleColor(color, look), look);
        if (worstContrast(roleColorCss(color), look) >= ROLE_TEXT_CONTRAST) continue;
        expect(contrast, `${roleColorCss(color)} in ${look}`).toBeGreaterThanOrEqual(ROLE_TEXT_CONTRAST);
        expect(contrast, `${roleColorCss(color)} in ${look}`).toBeLessThan(ROLE_TEXT_CONTRAST + 0.25);
      }
    }
  });

  it("answers the same colour twice, and clamps a value outside the colour space", () => {
    expect(readableRoleColor(0x206694, "sky-dark")).toBe(readableRoleColor(0x206694, "sky-dark"));
    expect(readableRoleColor(-5, "relay-dark")).toBe(readableRoleColor(0, "relay-dark"));
    expect(readableRoleColor(0x1000000, "relay-dark")).toBe(readableRoleColor(0xffffff, "relay-dark"));
  });
});
