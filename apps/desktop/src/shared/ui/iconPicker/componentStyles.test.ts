import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

// The cascade layer order is declared once, in styles/layers.css, and main.tsx imports that file
// before anything else. The stylesheets the components import (GameIcon, the icon picker, the
// noise overlay) reach the browser ahead of styles/index.css, so they only fill layers: the first
// layer statement the browser reads fixes the order of them all, and a restated list would go
// stale the day a layer is added.

const LAYERS_URL = new URL("../../../styles/layers.css", import.meta.url);
const INDEX_URL = new URL("../../../styles/index.css", import.meta.url);
const MAIN_URL = new URL("../../../main.tsx", import.meta.url);
const CANONICAL = layerStatement(readFileSync(LAYERS_URL, "utf8"));
const STYLESHEETS = {
  "GameIcon.css": new URL("../icons/game/GameIcon.css", import.meta.url),
  "iconPicker.css": new URL("./iconPicker.css", import.meta.url),
  "Noise.css": new URL("../effects/Noise.css", import.meta.url),
};

/** The layers named by the first `@layer a, b, c;` statement of `css`, in order. */
function layerStatement(css: string): string[] {
  const match = /@layer\s+([^{;]+);/u.exec(css);
  expect(match).not.toBeNull();
  return (match as RegExpExecArray)[1].split(",").map((name) => name.trim());
}

/** The module specifiers a source file imports, in the order it imports them. */
function importSpecifiers(source: string): string[] {
  const statement = /^import\s+(?:[^"';]*?\s+from\s+)?["']([^"']+)["'];/gmu;
  return [...source.matchAll(statement)].map((match) => match[1]);
}

describe("the layer order", () => {
  it("names every layer of the design system once, lowest priority first", () => {
    expect(CANONICAL[0]).toBe("hub.legacy");
    expect(CANONICAL[CANONICAL.length - 1]).toBe("hub.a11y");
    expect(new Set(CANONICAL).size).toBe(CANONICAL.length);
  });

  it("is imported by main.tsx before the app, whose stylesheets would otherwise set it", () => {
    const imports = importSpecifiers(readFileSync(MAIN_URL, "utf8"));
    expect(imports[0]).toBe("./styles/layers.css");
    expect(imports).toContain("./app/mountDesktopApp");
    expect(imports).toContain("./styles/index.css");
  });

  it("is the first import of styles/index.css too", () => {
    const first = /@import\s+url\(["']([^"']+)["']\)/u.exec(readFileSync(INDEX_URL, "utf8"));
    expect(first?.[1]).toBe("./layers.css");
  });
});

describe("the component stylesheets", () => {
  for (const [name, url] of Object.entries(STYLESHEETS)) {
    const css = readFileSync(url, "utf8");

    it(`${name} declares no layer order of its own`, () => {
      expect(css).not.toMatch(/@layer\s+[^{;]*;/u);
    });

    it(`${name} puts every rule in a known layer and never uses !important`, () => {
      const blocks = [...css.matchAll(/@layer\s+([^{;]+)\{/gu)].map((match) => match[1].trim());
      expect(blocks.length).toBeGreaterThan(0);
      for (const block of blocks) expect(CANONICAL, block).toContain(block);
      expect(css).not.toContain("!important");
    });
  }
});
