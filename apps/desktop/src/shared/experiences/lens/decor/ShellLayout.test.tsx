import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import postcss, { type Container, type Document } from "postcss";

import type { ShellLayoutProps } from "../../../theme/decorSlots";
import { byRole, parseMarkup, type MarkupNode } from "../../../../test/markup";
import { ShellLayout } from "./ShellLayout";
import { CURRENT_LENS_PX, LENS_PX, RING_PX } from "./SpaceSwitcher";
import { Wordmark } from "./Wordmark";

// Vitest's CSS loader stubs ?raw here; read the actual source without adding Node type dependencies.
const sourceReader = await vi.importActual<{
  readFileSync(path: URL, encoding: "utf8"): string;
}>("node:fs");
const lensSkin = sourceReader.readFileSync(new URL("../../../../styles/skins/shell-lens.css", import.meta.url), "utf8");
const sharedScrollSkin = sourceReader.readFileSync(new URL("../../../../styles/skins/switcher-scroll.css", import.meta.url), "utf8");

function nodes(node: MarkupNode): MarkupNode[] {
  return [node, ...node.children.flatMap(nodes)];
}
function render(brand: ShellLayoutProps["brand"] = <Wordmark size="md" />): string {
  return renderToStaticMarkup(
    <ShellLayout
      brand={brand}
      home={<button data-slot="home">Home</button>}
      sysnav={<nav data-slot="sysnav" aria-label="System navigation" />}
      switcher={<nav data-slot="dock" aria-label="Dock" />}
      search={<button data-slot="search">Search</button>}
      status={<span data-slot="status">Online</span>}
      windowControls={<div data-slot="window-controls" />}
      nav={<aside data-slot="nav" />}
      stage={<main data-slot="stage" />}
      context={<aside data-slot="context" />}
      world={<div data-slot="world" />}
      bannerLabel="Window title bar"
      regionFrame={() => undefined}
    />,
  );
}
function declarations(selector: string): Record<string, string> {
  const matches: Record<string, string>[] = [];
  postcss.parse(lensSkin).walkRules((rule) => {
    if (rule.selector !== selector) return;
    // Test the normal layout; forced-colour/container overrides are distinct conditional rules.
    for (let ancestor: Container | Document | undefined = rule.parent; ancestor !== undefined; ancestor = ancestor.parent) {
      if (ancestor.type === "atrule") return;
    }
    const props: Record<string, string> = {};
    rule.each((node) => { if (node.type === "decl") props[node.prop] = node.value; });
    matches.push(props);
  });
  expect(matches, selector).toHaveLength(1);
  return matches[0];
}

describe("Lens top-centre Dock", () => {
  it("places Dock and search together between system navigation and the right-side controls", () => {
    const html = render();
    const header = byRole(html, "banner", "Window title bar")!;
    const groups = header.children.filter((node) => node.attrs["data-scope"] === "lens-band");
    expect(groups.map((node) => node.attrs["data-part"])).toEqual(["start", "centre", "end"]);
    expect(nodes(groups[0]).filter((node) => node.attrs["data-slot"]).map((node) => node.attrs["data-slot"])).toEqual(["sysnav"]);
    expect(nodes(groups[1]).filter((node) => node.attrs["data-slot"]).map((node) => node.attrs["data-slot"])).toEqual(["dock", "search"]);
    expect(nodes(groups[2]).filter((node) => node.attrs["data-slot"]).map((node) => node.attrs["data-slot"])).toEqual(["status", "window-controls"]);
    expect(nodes(parseMarkup(html)).filter((node) => node.attrs["data-slot"] === "dock")).toHaveLength(1);
    expect(header.children.find((node) => node.attrs["data-part"] === "titlebar-drag")?.attrs).toMatchObject({
      "data-tauri-drag-region": "", "aria-hidden": "true",
    });
  });

  it("removes the obsolete aperture mark while keeping the brand slot before navigation for C15", () => {
    for (const size of ["sm", "md", "lg"] as const) {
      expect(renderToStaticMarkup(<Wordmark size={size} />)).toBe("");
    }
    expect(nodes(parseMarkup(render())).some((node) => node.tag === "svg")).toBe(false);
    const header = byRole(render(<span data-slot="future-brand">Hub</span>), "banner", "Window title bar")!;
    const start = header.children.find((node) => node.attrs["data-scope"] === "lens-band" && node.attrs["data-part"] === "start")!;
    expect(start.children.map((node) => node.attrs["data-slot"])).toEqual(["future-brand", "sysnav"]);
  });

  it("gives the centre's remaining width to a scroller beside bounded compact search", () => {
    const centre = declarations(".hub-scope-lens-band.hub-part-centre");
    expect(centre).toMatchObject({ display: "flex", flex: "1 1 0", "min-width": "0", height: "100%" });
    expect(declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-root')).toMatchObject({
      position: "relative", flex: "1 1 0", width: "auto", "min-width": "0", height: "100%",
    });
    expect(declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-list')).toMatchObject({
      flex: "1 1 0", height: "100%", "justify-content": "safe center",
    });
    expect(declarations('[data-layout="lens"] .hub-scope-search-pill.hub-part-root').flex).toBe("0 0 clamp(128px, 10vw, 176px)");
    expect(declarations(".hub-scope-lens-band.hub-part-start").width).toBe("auto");
    expect(declarations(".hub-scope-lens-band.hub-part-end")["min-width"]).toBe("0");
  });

  it("centres a fitting place cluster with an explicit start fallback for overflowing or older engines", () => {
    const alignment: string[] = [];
    postcss.parse(lensSkin).walkRules((rule) => {
      if (rule.selector !== '[data-layout="lens"] .hub-scope-switcher.hub-part-list') return;
      rule.walkDecls("justify-content", (decl) => { alignment.push(decl.value); });
    });
    expect(alignment).toEqual(["flex-start", "safe center"]);
  });

  it("uses stronger symmetric top-Dock padding than the shared sidebar rule without changing scroll alignment", () => {
    const topDock = '[data-layout="lens"] .hub-scope-switcher.hub-part-root > .hub-scope-switcher.hub-part-list[data-scroller]';
    expect(declarations(topDock)["padding-inline"]).toBe("var(--hub-space-2)");
    const sidebar = '[data-layout="lens"] .hub-scope-switcher.hub-part-list[data-scroller]';
    const oldPadding: string[] = [];
    postcss.parse(sharedScrollSkin).walkRules((rule) => {
      if (rule.selector === sidebar) rule.walkDecls("padding-inline", (decl) => { oldPadding.push(decl.value); });
    });
    expect(oldPadding).toEqual(["16px 6px"]);
    // Both rules share the same .hub-exp-lens scope/layer; these selectors contain only classes,
    // attributes and combinators. Two additional root classes beat the later shared padding rule.
    const weight = (selector: string) => {
      expect(selector).not.toMatch(/[#:]/);
      return selector.match(/\.[a-zA-Z0-9_-]+|\[[^\]]+\]/g)?.length ?? 0;
    };
    expect(weight(topDock)).toBeGreaterThan(weight(sidebar));
    expect(declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-list')["justify-content"]).toBe("safe center");
  });

  it("keeps raster/FLIP sizes aligned with CSS and reserves enough chrome for the current index dot", () => {
    expect([LENS_PX, CURRENT_LENS_PX, RING_PX]).toEqual([42, 50, 2]);
    const inactive = declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-item');
    const current = declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-item[aria-current="page"]');
    expect(Number.parseFloat(inactive["--_lens"])).toBe(LENS_PX);
    expect(Number.parseFloat(current["--_lens"])).toBe(CURRENT_LENS_PX);
    expect(CURRENT_LENS_PX - LENS_PX).toBe(8);
    const chrome = Number.parseFloat(declarations(".hub-scope-shell.hub-part-root")["--hub-layout-chrome-h"]);
    const index = declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-item[aria-current="page"]::after');
    expect((chrome - CURRENT_LENS_PX) / 2 + CURRENT_LENS_PX - Number.parseFloat(index["inset-block-end"])).toBeLessThan(chrome);
    expect(declarations('[data-layout="lens"] .hub-scope-shell.hub-part-nav')["padding-block-start"]).toBe("0");
    expect(lensSkin).not.toContain("padding-block-start: var(--hub-layout-switcher-extent)");
  });
});
