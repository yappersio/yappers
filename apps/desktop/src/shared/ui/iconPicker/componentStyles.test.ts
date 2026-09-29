import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

// GameIcon and the picker import their own stylesheets, so a build can place them ahead of
// styles/layers.css. Whichever stylesheet reaches the browser first fixes the cascade layer
// order, so each of these must open with the same list as layers.css.

const LAYERS_URL = new URL("../../../styles/layers.css", import.meta.url);
const CANONICAL = layerStatement(readFileSync(LAYERS_URL, "utf8"));
const STYLESHEETS = {
  "GameIcon.css": new URL("../icons/game/GameIcon.css", import.meta.url),
  "iconPicker.css": new URL("./iconPicker.css", import.meta.url),
};

/** The layers named by the first `@layer a, b, c;` statement of `css`, in order. */
function layerStatement(css: string): string[] {
  const match = /@layer\s+([^{;]+);/u.exec(css);
  expect(match).not.toBeNull();
  return (match as RegExpExecArray)[1].split(",").map((name) => name.trim());
}

describe("the component stylesheets", () => {
  for (const [name, url] of Object.entries(STYLESHEETS)) {
    const css = readFileSync(url, "utf8");

    it(`${name} opens with the layer order of styles/layers.css`, () => {
      expect(layerStatement(css)).toEqual(CANONICAL);
      expect(css.indexOf("@layer")).toBe(css.search(/@layer\s+[^{;]+;/u));
    });

    it(`${name} puts every rule in a known layer and never uses !important`, () => {
      const blocks = [...css.matchAll(/@layer\s+([^{;]+)\{/gu)].map((match) => match[1].trim());
      expect(blocks.length).toBeGreaterThan(0);
      for (const block of blocks) expect(CANONICAL, block).toContain(block);
      expect(css).not.toContain("!important");
    });
  }
});
