import { describe, expect, it } from "vitest";

// The type scale guard (design-system 3.6, typography pass 2026-12-04): no stylesheet outside the
// token files writes a literal size, weight, line height, tracking or family, and every role's
// size and line come from the scale's steps.

const inventoryModule: string = "../../../e2e/visual-style-inventory.mjs";
const { inspectStylesheet } = (await import(/* @vite-ignore */ inventoryModule)) as {
  inspectStylesheet(file: string, css: string): {
    violations: { kind: string; file: string; line: number; property: string; value: string }[];
  };
};
const nodeFs: string = "node:fs";
const { readFileSync, readdirSync, statSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL | string, encoding: "utf8"): string;
  readdirSync(path: URL | string): string[];
  statSync(path: URL | string): { isDirectory(): boolean };
};

const srcUrl = new URL("../../", import.meta.url);

function cssFiles(dir: URL, prefix = ""): string[] {
  return readdirSync(dir).flatMap((name) => {
    const url = new URL(name, dir);
    if (statSync(url).isDirectory()) return cssFiles(new URL(`${name}/`, dir), `${prefix}${name}/`);
    return name.endsWith(".css") ? [`${prefix}${name}`] : [];
  });
}

const EXPERIENCES = ["sky", "night", "lens", "horizon", "pixel", "relay", "terminal"];
const ROLES = [
  "page-title", "space-title", "channel-title", "panel-title", "dialog-title", "section-label", "nav-item",
  "body", "author", "row-title", "meta", "caption", "micro", "badge", "button", "kicker", "brand", "code",
];

describe("the type scale", () => {
  it("no stylesheet outside the token files writes literal typography", () => {
    const raw = cssFiles(srcUrl)
      .flatMap((file) => inspectStylesheet(file, readFileSync(new URL(file, srcUrl), "utf8")).violations)
      .filter((violation) => violation.kind === "raw-typography")
      .map((violation) => `${violation.file}:${violation.line} ${violation.property}: ${violation.value}`);
    expect(raw).toEqual([]);
  });

  it("the rule flags literals and accepts tokens, keywords and token-derived art sizes", () => {
    const kinds = (css: string) => inspectStylesheet("features/a.css", css).violations.map((v) => v.kind);
    expect(kinds(".a { font-size: 13px; }")).toEqual(["raw-typography"]);
    expect(kinds(".a { font-weight: 600; }")).toEqual(["raw-typography"]);
    expect(kinds('.a { font-family: "Segoe UI", sans-serif; }')).toEqual(["raw-typography"]);
    expect(kinds(".a { font: 400 12px/1.4 var(--hub-font-ui); }")).toEqual(["raw-typography"]);
    expect(kinds(".a { font: var(--hub-type-caption); line-height: 1; letter-spacing: 0; }")).toEqual([]);
    expect(kinds(".a { font-size: calc(var(--hub-font-size-2xs) - var(--hub-space-1)); }")).toEqual([]);
    expect(kinds('@font-face { font-family: "X"; font-weight: 300 700; }')).toEqual([]);
    expect(inspectStylesheet("styles/tokens/foundation.css", ":root { --x: 1; } .a { font-size: 13px; }").violations).toEqual([]);
  });

  for (const experience of EXPERIENCES) {
    it(`${experience}'s roles take their size and line from the scale`, () => {
      const css = readFileSync(new URL(`styles/tokens/experiences/${experience}.css`, srcUrl), "utf8");
      for (const role of ROLES) {
        const value = css.match(new RegExp(`--hub-type-${role}: ([^;]+);`))?.[1] ?? "";
        expect(value, `${experience} ${role}`).toMatch(
          /^(400|500|600|700) var\(--hub-font-size-[a-z0-9]+\)\/var\(--hub-line-[a-z0-9-]+\) /,
        );
      }
    });
  }

  it("every title role of a look shares that look's family and weight", () => {
    for (const experience of EXPERIENCES) {
      const css = readFileSync(new URL(`styles/tokens/experiences/${experience}.css`, srcUrl), "utf8");
      const titles = ["page-title", "space-title", "channel-title", "dialog-title", "panel-title"].map((role) => {
        const value = css.match(new RegExp(`--hub-type-${role}: ([^;]+);`))![1];
        return `${value.split(" ")[0]} ${value.slice(value.indexOf(") ", value.indexOf("/")) + 2)}`;
      });
      expect(new Set(titles).size, `${experience}: ${titles.join(" | ")}`).toBe(1);
    }
  });
});
