// Structural guards for two layout fixes read from the CSS (the failure is geometry no unit sees):
// the device map card's heading wraps instead of truncating, and Horizon's nav column leaves its
// scroller room after the last item so the fade above the footer never hides it.

import { beforeAll, describe, expect, it, vi } from "vitest";

let read: (path: string) => string = () => "";
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  read = (path) => readFileSync(new URL(path, import.meta.url), "utf8").replace(/\r?\n/g, "\n");
});

describe("the device map card", () => {
  it("lets its heading and readout wrap instead of ending in an ellipsis", () => {
    const css = read("./features/devices.css");
    expect(css).toMatch(/\[data-panel="device-map"\][^{]*hub-part-header \{ flex-wrap: wrap; \}/);
    expect(css).toMatch(/\[data-panel="device-map"\][^{]*hub-part-title \{[^}]*white-space: normal/);
    expect(css).toMatch(/\.devices-network-readout > span \{[^}]*white-space: normal/);
  });
});

describe("Horizon's nav column", () => {
  it("keeps 28px after the last item, the height of the fade above the footer", () => {
    const css = read("./skins/shell-horizon.css");
    const block = css.slice(css.indexOf(".hub-scope-shell.hub-part-nav-content {"));
    expect(block.slice(0, block.indexOf("}"))).toMatch(/padding-block-end: 28px/);
  });
});
