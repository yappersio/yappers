import { describe, expect, it, vi } from "vitest";
import postcss, { type Container, type Document } from "postcss";

import { CURRENT_LENS_PX, LENS_PX, RING_PX } from "./SpaceSwitcher";

// Vitest's CSS loader stubs ?raw here; read the actual source without adding Node type dependencies.
const sourceReader = await vi.importActual<{
  readFileSync(path: URL, encoding: "utf8"): string;
}>("node:fs");
const lensSkin = sourceReader.readFileSync(new URL("../../../../styles/skins/shell-lens.css", import.meta.url), "utf8");

function declarations(selector: string): Record<string, string> {
  const matches: Record<string, string>[] = [];
  postcss.parse(lensSkin).walkRules((rule) => {
    if (rule.selector.replace(/\s+/g, " ") !== selector) return;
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
  it("keeps raster/FLIP sizes aligned with CSS and reserves enough chrome for the current index dot", () => {
    expect([LENS_PX, CURRENT_LENS_PX, RING_PX]).toEqual([42, 50, 2]);
    const inactive = declarations('[data-layout="lens"] ' +
      ':where(.hub-scope-switcher.hub-part-root:not([data-empty-dock])) ' +
      '.hub-scope-switcher.hub-part-item');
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
