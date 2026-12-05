// Horizon's pre-product strip: the wordmark pill and the window-controls pill are one matched
// pair (same height, same centre line, same inset from the window edges). Read from the CSS,
// because the failure is geometry no unit of the model can see.

import { beforeAll, describe, expect, it, vi } from "vitest";

let css = "";
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  css = readFileSync(new URL("./skins/onboarding-horizon.css", import.meta.url), "utf8").replace(/\r?\n/g, "\n");
});

function block(selector: string): string {
  const at = css.indexOf(selector);
  expect(at, selector).toBeGreaterThan(-1);
  return css.slice(at, css.indexOf("}", at));
}

describe("Horizon's pre-product strip pills", () => {
  it("gives the wordmark and the controls the same height token", () => {
    expect(css).toMatch(/--horizon-strip-pill-h: 34px/);
    expect(block("> .hub-part-wordmark {")).toMatch(/block-size: var\(--horizon-strip-pill-h\)/);
    expect(block(".hub-scope-window-controls.hub-part-root {")).toMatch(/block-size: var\(--horizon-strip-pill-h\)/);
  });

  it("puts the controls on the strip's centre line and insets them like the wordmark", () => {
    const controls = block(".hub-scope-window-controls.hub-part-root {");
    expect(controls).toMatch(/align-self: center/);
    expect(controls).toMatch(/margin-inline: 0 var\(--hub-space-3\)/);
  });

  it("keeps each key a comfortable target", () => {
    expect(block(":is(.hub-part-minimize, .hub-part-maximize, .hub-part-close) {")).toMatch(/inline-size: 40px/);
  });
});
