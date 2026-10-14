import { describe, expect, it } from "vitest";
const inventoryModule: string = "../../../e2e/visual-style-inventory.mjs";
const { inspectStylesheet } = await import(/* @vite-ignore */ inventoryModule) as { inspectStylesheet(file: string, css: string): { violations: {kind: string; line: number}[]; definitions: string[]; uses: {file: string; line: number; token: string}[] } };

const kinds = (file: string, css: string) => inspectStylesheet(file, css).violations.map(v => v.kind);
describe("visual declaration inventory", () => {
  it("ignores comments and selectors, without inventing token definitions from comments", () => {
    const result = inspectStylesheet("features/a.css", "/* #fff border-radius:4px; --hub-missing:0; */ #abc { color:var(--hub-missing); }");
    expect(result.violations).toEqual([]); expect(result.definitions).toEqual([]);
    expect(result.uses).toEqual([{file:"features/a.css",line:1,token:"--hub-missing"}]);
  });
  it("allows look palette definitions, but rejects paint consumers in a token file", () => {
    expect(kinds("styles/tokens/looks/sky-light.css", ".hub-look-sky-light { --hub-accent:#123456; color:#123456; }")).toEqual(["raw-color"]);
  });
  it("allows generated preview definitions and rejects feature-local palettes", () => {
    expect(kinds("styles/tokens/previews.css", "[data-hub-preview]{--hub-accent:#123456}")).toEqual([]);
    expect(kinds("features/a.css", ".a {--local:#123456;color:var(--local)}")).toEqual(["raw-color"]);
  });
  it("allows only a marked, own-prefix pack definition on its top-level look class", () => {
    const good="/* PACK TOKENS */ .hub-look-sky-light {--sky-glass:#fff;}";
    expect(kinds("styles/skins/shell-sky.css",good)).toEqual([]);
    for(const bad of [good.replace('PACK TOKENS','comment'),good.replace('--sky-','--night-'),good.replace('.hub-look-sky-light','.other'),good.replace('--sky-glass:','background:')])
      expect(kinds("styles/skins/shell-sky.css",bad)).toEqual(["raw-color"]);
  });
  it("detects nested consumers and corner radii, with source line numbers", () => {
    const result=inspectStylesheet("mobile/a.css","@layer hub.mobile {\n.a { &:hover { background:#123; border-start-start-radius:4px; z-index:2; } } }");
    expect(result.violations.map(v=>v.kind)).toEqual(["raw-color","raw-radius","raw-z-index"]);
    expect(result.violations.every(v=>v.line===2)).toBe(true);
  });
  it("distinguishes a derived channel token from a hardcoded palette", () => {
    expect(kinds("features/a.css",".a {color:rgb(var(--hub-channels) / .8);background:rgb(1 2 3);}")).toEqual(["raw-color"]);
  });
  it("accepts complete shadow token expressions, never a trailing local recipe", () => {
    expect(kinds("features/a.css",".a {box-shadow:var(--hub-shadow, var(--other)),var(--focus);}")).toEqual([]);
    expect(kinds("features/a.css",".a {box-shadow:var(--hub-shadow),0 0 0 2px currentColor;}")).toEqual(["raw-shadow"]);
  });
  it("keeps durations owned by token definitions and glass owned by shared materials", () => {
    expect(kinds("styles/tokens/foundation.css",":root{--hub-fixed:120ms;}")).toEqual([]);
    expect(kinds("features/a.css",".a {transition:opacity 120ms;backdrop-filter:blur(6px);}")).toEqual(["raw-motion-time","local-glass-recipe"]);
    expect(kinds("styles/materials/surfaces.css",".a {backdrop-filter:blur(6px);}")).toEqual([]);
  });
});
