import { describe, expect, it } from "vitest";

import { BUILT_IN_THEMES } from "./builtInThemes";
import { COLOUR_CONTRACT } from "./colourContract";
import { parseLookTokens } from "./contrastPairs";
import { LOOK_IDS, type LookId } from "./experiences";
import {
  composeThemeTokens,
  concretizeValue,
  findTokenCycle,
  parseTheme,
  serializeTheme,
  themeFileName,
  themeFromLook,
  THEME_MAX_BYTES,
  validateTheme,
  validateThemeSource,
  type ThemeFile,
} from "./themeData";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

function lookTokens(look: LookId): Record<string, string> {
  return parseLookTokens(
    readFileSync(new URL(`../../styles/tokens/looks/${look}.css`, import.meta.url), "utf8"),
  );
}

const SKY = lookTokens("sky-light");
const MINIMAL: ThemeFile = {
  format: 1,
  name: "Sand",
  author: "Mira",
  base: "sky",
  scheme: "light",
  colours: { "--hub-accent": "#0f6b62" },
};

const file = (patch: Record<string, unknown> = {}): Record<string, unknown> => ({
  ...MINIMAL,
  colours: { ...MINIMAL.colours },
  ...patch,
});

function expectError(input: unknown, code: string, base = SKY): void {
  const result = validateTheme(input, base);
  expect(result.ok, JSON.stringify(result)).toBe(false);
  if (!result.ok) expect(result.error.code).toBe(code);
}

describe("the theme file", () => {
  it("accepts a minimal recolour and gives values back canonically", () => {
    const result = parseTheme(file({
      name: "  Sand  ",
      colours: {
        "--hub-text-primary": "RGB(43 33 24)",
        "--hub-accent": "#0F6B62",
      },
      structure: { radius: "soft", type: "mono" },
    }));
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.theme).toMatchObject({
      format: 1,
      name: "Sand",
      author: "Mira",
      base: "sky",
      scheme: "light",
      structure: { radius: "soft", type: "mono" },
    });
    expect(result.theme.colours).toEqual({
      "--hub-text-primary": "#2b2118",
      "--hub-accent": "#0f6b62",
    });
  });

  it("keeps the contract order in export, not the file's order", () => {
    const result = parseTheme(file({
      colours: { "--hub-text-body": "#111111", "--hub-accent": "#0f6b62" },
    }));
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(Object.keys(result.theme.colours)).toEqual(
        COLOUR_CONTRACT.map((token) => token.name).filter(
          (name) => name === "--hub-text-body" || name === "--hub-accent",
        ),
      );
    }
  });

  it("accepts each declared value shape", () => {
    const shapes: Record<string, string> = {
      "--hub-text-primary": "rgba(20, 30, 40, 0.5)",
      "--hub-surface-raised": "linear-gradient(180deg, rgba(1, 2, 3, 0.4), transparent 70%), #101820",
      "--hub-shadow-panel": "0 10px 24px -12px rgba(2, 9, 26, 0.65), inset 0 0 0 1px #ffffff",
      "--hub-panel-opacity": "85.5%",
      "--hub-surface-overlay": "color-mix(in srgb, var(--hub-surface-overlay-solid) var(--hub-panel-opacity), transparent)",
      "--hub-line-default": "var(--hub-text-secondary)",
    };
    const result = parseTheme(file({ colours: shapes }));
    expect(result.ok, JSON.stringify(result)).toBe(true);
    if (result.ok) {
      expect(result.theme.colours["--hub-shadow-panel"]).toBe("0 10px 24px -12px rgba(2, 9, 26, 0.65), inset 0 0 0 1px #ffffff");
      expect(result.theme.colours["--hub-panel-opacity"]).toBe("85.5%");
    }
  });

  it("accepts color-scheme only when it matches the theme's scheme", () => {
    expect(parseTheme(file({ colours: { ...MINIMAL.colours, "color-scheme": "light" } })).ok).toBe(true);
    expectError(file({ colours: { ...MINIMAL.colours, "color-scheme": "dark" } }), "value");
  });

  it.each([
    ["no format", Object.fromEntries(Object.entries(file()).filter(([key]) => key !== "format")), "shape"],
    ["format 2", file({ format: 2 }), "format"],
    ["no name", file({ name: "" }), "name"],
    ["long name", file({ name: "n".repeat(65) }), "name"],
    ["bidi name", file({ name: "Evil\u202Ename" }), "name"],
    ["no author", file({ author: " " }), "author"],
    ["unknown base", file({ base: "aurora" }), "base"],
    ["unknown scheme", file({ scheme: "sepia" }), "scheme"],
    ["light night", file({ base: "night", scheme: "light" }), "look"],
    ["no colours", file({ colours: [] }), "colours"],
    ["empty theme", file({ colours: {} }), "empty"],
    ["unknown token", file({ colours: { "--hub-terminal-ink": "#000000" } }), "token"],
    ["unknown structure", file({ structure: { density: "compact" } }), "structure"],
    ["unknown radius", file({ structure: { radius: "huge" } }), "structure"],
    ["unknown type", file({ structure: { type: "serif" } }), "structure"],
    ["unknown top-level key", file({ backdrops: [] }), "shape"],
    ["colour as percentage", file({ colours: { "--hub-text-primary": "90%" } }), "value"],
    ["percentage as colour", file({ colours: { "--hub-panel-opacity": "#ffffff" } }), "value"],
    ["shadow as colour", file({ colours: { "--hub-shadow-panel": "#ffffff" } }), "value"],
    ["paint as shadow", file({ colours: { "--hub-shadow-panel": "linear-gradient(#fff, #000)" } }), "value"],
    ["unknown var", file({ colours: { "--hub-text-primary": "var(--hub-nope)" } }), "forbidden"],
    ["unknown var with fallback", file({ colours: { "--hub-text-primary": "var(--nope, #ffffff)" } }), "forbidden"],
    ["url", file({ colours: { "--hub-surface-raised": "url(https://example.test/a.png)" } }), "forbidden"],
    ["attr", file({ colours: { "--hub-text-primary": "attr(data-colour)" } }), "forbidden"],
    ["image-set", file({ colours: { "--hub-surface-raised": "image-set(#fff 1x)" } }), "forbidden"],
    ["semicolon", file({ colours: { "--hub-text-primary": "#fff; background: red" } }), "forbidden"],
    ["brace", file({ colours: { "--hub-text-primary": "#fff}" } }), "forbidden"],
    ["comment", file({ colours: { "--hub-text-primary": "#fff/*x*/" } }), "forbidden"],
    ["escape", file({ colours: { "--hub-text-primary": "\\75 rl(x)" } }), "forbidden"],
    ["non-ASCII", file({ colours: { "--hub-text-primary": "#fffé" } }), "forbidden"],
    ["bad gradient", file({ colours: { "--hub-surface-raised": "linear-gradient(#fff)" } }), "value"],
    ["bad shadow", file({ colours: { "--hub-shadow-panel": "0 #ffffff" } }), "value"],
    ["self reference", file({ colours: { "--hub-text-primary": "var(--hub-text-primary)" } }), "cycle"],
  ])("rejects %s", (_name, input, code) => {
    expectError(input, code);
  });

  it("rejects a file over the size cap before parsing it", () => {
    const result = validateThemeSource(" ".repeat(THEME_MAX_BYTES + 1), SKY);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error.code).toBe("size");
  });

  it("rejects low contrast against every Appendix A floor", () => {
    expectError(file({ colours: { "--hub-text-primary": "#f0f3ef" } }), "contrast");
    expectError(file({ colours: { "--hub-accent": "#f0f3ef" } }), "contrast");
    expectError(file({ colours: { "--hub-text-placeholder": "#f7f7f7" } }), "contrast");
  });

  it("writes the whole look as a theme, and it passes every check", () => {
    for (const look of LOOK_IDS) {
      const base = lookTokens(look);
      const theme = themeFromLook(look, base, "Export", "Yappers");
      expect(Object.keys(theme.colours).length, look).toBeGreaterThanOrEqual(150);
      const result = validateTheme(theme, base);
      expect(result.ok, `${look}: ${result.ok ? "" : JSON.stringify(result.error)}`).toBe(true);
    }
  });

  it("keeps the five built-in Threshold themes valid", () => {
    const terminal = lookTokens("terminal-dark");
    for (const { id, theme } of BUILT_IN_THEMES) {
      const result = validateTheme(theme, terminal);
      expect(result.ok, `${id}: ${result.ok ? "" : JSON.stringify(result.error)}`).toBe(true);
    }
  });

  it("keeps the capture fixtures valid", () => {
    for (const [name, look] of [["theme-sand.json", "sky-light"], ["theme-ember.json", "terminal-dark"]] as const) {
      const text = readFileSync(new URL(`../../../e2e/preview/fixtures/${name}`, import.meta.url), "utf8");
      const result = validateThemeSource(text, lookTokens(look));
      expect(result.ok, `${name}: ${result.ok ? "" : JSON.stringify(result.error)}`).toBe(true);
    }
  });

  it("composes overrides over the base and finds a cycle", () => {
    const tokens = composeThemeTokens(SKY, {
      ...MINIMAL,
      colours: { "--hub-text-primary": "var(--hub-text-secondary)" },
    });
    expect(tokens["text-primary"]).toBe("var(--hub-text-secondary)");
    expect(findTokenCycle(tokens)).toBeNull();
    expect(findTokenCycle({ ...tokens, "text-secondary": "var(--hub-text-primary)" })).not.toBeNull();
  });

  it("resolves known vars and unknown ones with their fallback for export", () => {
    expect(concretizeValue("var(--hub-text-secondary)", SKY)).toBe(SKY["text-secondary"]);
    expect(concretizeValue("var(--person-color, #eef3ff)", SKY)).toBe("#eef3ff");
    expect(concretizeValue("linear-gradient(180deg, var(--space-accent, #45e3ff), transparent)", SKY))
      .toBe("linear-gradient(180deg, #45e3ff, transparent)");
  });

  it("round-trips through the file the user saves and names it safely", () => {
    const text = serializeTheme({ ...MINIMAL, name: "Sand & Sea" });
    const result = validateThemeSource(text, SKY);
    expect(result.ok).toBe(true);
    expect(themeFileName({ name: "Sand & Sea" })).toBe("yappers-theme-sand-sea.json");
    expect(themeFileName({ name: "İnci" })).toBe("yappers-theme-inci.json");
    expect(themeFileName({ name: "???" })).toBe("yappers-theme-theme.json");
  });
});
