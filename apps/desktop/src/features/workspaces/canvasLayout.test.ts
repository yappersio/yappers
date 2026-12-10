import { describe, expect, it, vi } from "vitest";

import route from "./WorkspaceRoute.tsx?raw";
const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const css = readFileSync(new URL("../../styles/features/workspaces.css", import.meta.url), "utf8");

describe("canvas layout guards", () => {
  it("watches only <html>'s class for the look, never the whole tree (every hover class re-measured the stage)", () => {
    const observe = route.slice(route.indexOf("themes.observe("), route.indexOf("measure();", route.indexOf("themes.observe(")));
    expect(observe).toContain('attributeFilter: ["class"]');
    expect(observe).not.toContain("subtree");
  });

  it("keeps Relay's cut corner off the header's first control and a narrow pane's title readable", () => {
    expect(css).toMatch(/\.hub-exp-relay \.workspace-window-header \{ padding-inline-start:calc\(var\(--hub-cut-m\) \+ 6px\)/);
    expect(css).toMatch(/@container \(max-width:300px\) \{ \.workspace-window \.workspace-window-calls \{ display:none; \} \}/);
    expect(css).toMatch(/\.workspace-window-identity \{ min-inline-size:5ch; \}/);
  });
});
