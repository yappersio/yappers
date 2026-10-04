import {describe, expect, it, vi} from "vitest";
const {readFileSync} = await vi.importActual<{readFileSync(path:URL,encoding:"utf8"):string}>("node:fs");
const css = readFileSync(new URL("../../styles/skins/shell-horizon.css",import.meta.url),"utf8");

describe("Horizon sidebar frame contract", () => {
  it("aligns Members with its own header beside the stage-bounded channel bar", () => {
    expect(css).toContain(".hub-scope-shell.hub-part-context > .hub-scope-sheet.hub-part-content");
    expect(css).not.toContain("data-channel-header-span");
  });
  it("keeps closed/open layout targets distinct without per-frame grid/width transitions", () => {
    expect(css).toContain("--hub-context-stage-min: 320px");
    expect(css).toContain("--hub-context-dock-standard: true");
    expect(css).toContain("minmax(0, 1fr) 0 0 var(--_trail)");
    expect(css).toContain("minmax(0, 1fr) var(--hub-layout-gap) auto");
    expect(css).not.toMatch(/transition\s*:[^;{}]*(?:grid-template|\bwidth\b|\bheight\b)/);
  });
});
