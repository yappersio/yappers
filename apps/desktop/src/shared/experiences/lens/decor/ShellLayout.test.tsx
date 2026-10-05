import { describe, expect, it, vi } from "vitest";
import postcss, { type Container, type Document } from "postcss";

import { CURRENT_LENS_PX, LENS_PX, RING_PX } from "./SpaceSwitcher";

// Vitest's CSS loader stubs ?raw here; read the actual source without adding Node type dependencies.
const sourceReader = await vi.importActual<{
  readFileSync(path: URL, encoding: "utf8"): string;
}>("node:fs");
const lensSkin = sourceReader.readFileSync(new URL("../../../../styles/skins/shell-lens.css", import.meta.url), "utf8");
const sharedScrollSkin = sourceReader.readFileSync(new URL("../../../../styles/skins/switcher-scroll.css", import.meta.url), "utf8");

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
  it("gives the centre's remaining width to a scroller beside bounded compact search", () => {
    const centre = declarations(".hub-scope-lens-band.hub-part-centre");
    expect(centre).toMatchObject({ display: "flex", flex: "1 1 0", "min-width": "0", height: "100%" });
    expect(declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-root')).toMatchObject({
      position: "relative", flex: "1 1 0", width: "auto", "min-width": "0", height: "100%",
    });
    expect(declarations('[data-layout="lens"] .hub-scope-switcher.hub-part-list')).toMatchObject({
      flex: "1 1 0", height: "100%", "justify-content": "safe center",
    });
    expect(declarations('[data-layout="lens"] .hub-scope-search-pill.hub-part-root').flex).toBe("0 0 clamp(184px, 14vw, 224px)");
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
