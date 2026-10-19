import { describe, expect, it, vi } from "vitest";
import html from "../../../index.html?raw";
const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const bootstrap = readFileSync(new URL("../../../public/cascade-layer-order.css", import.meta.url), "utf8");
const source = readFileSync(new URL("../../styles/layers.css", import.meta.url), "utf8");
const layerNames = (css: string) => css.match(/@layer\s+([^;{]+);/)?.[1].split(",").map((name) => name.trim());

describe("the initial CSS cascade", () => {
  it("establishes the complete layer order in a blocking head stylesheet before app scripts", () => {
    const head = html.slice(html.indexOf("<head>"), html.indexOf("</head>"));
    const link = '<link rel="stylesheet" href="/cascade-layer-order.css" />';
    expect(head).toContain(link);
    expect(head.indexOf(link)).toBeLessThan(head.indexOf("<script"));
    expect(head.match(/<link\b[^>]*rel="stylesheet"[^>]*>/)?.[0]).toBe(link);
    expect(head).not.toContain("<style");
  });

  it("keeps the early stylesheet and the source manifest in the design system order", () => {
    const expected = ["hub.legacy", "hub.reset", "hub.tokens", "hub.base", "hub.components", "hub.features", "hub.skins", "hub.mobile", "hub.mobile-skins", "hub.user-text", "hub.a11y"];
    expect(layerNames(bootstrap)).toEqual(expected);
    expect(layerNames(source)).toEqual(expected);
    // The public file only establishes order; it never introduces a competing style rule.
    expect(bootstrap.replace(/\/\*[\s\S]*?\*\//g, "").replace(/@layer\s+[^;]+;/, "").trim()).toBe("");
  });
});
