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

describe("Horizon desktop surface ownership", () => {
  it("keeps the shared stage clear behind People, DMs and channels, with a separate composer bar", () => {
    const css = read("./skins/panel-opacity.css").split("/* Horizon's world panes")[1]!;
    const stage = css.slice(0, css.indexOf("background: transparent;"));
    for (const part of ["space-channel", "messages-conversation", "people-stage"]) {
      expect(stage).toContain(`.hub-scope-${part}`);
    }
    expect(css).toMatch(/\[data-chat-surface\] \.hub-scope-composer\.hub-part-bar\s*\{\s*background: var\(--hub-composer-bg\)/);
    expect(css).toMatch(/nav\[data-drawer\][^{]*\{\s*background: var\(--hub-surface-overlay-solid\)/);
    expect(css).toMatch(/hub-scope-sheet\.hub-part-content\[role="dialog"\][^}]*background: var\(--hub-surface-overlay-solid\)/);
  });

  it("paints the glint under the glass and keeps the incoming slot above the entire outgoing stack", () => {
    const css = read("./skins/shell-horizon.css");
    expect(css).toMatch(/hub-part-glint \{[^}]*z-index: var\(--hub-layer-local-base\)/);
    expect(css).toMatch(/hub-part-glass \{[^}]*z-index: var\(--hub-layer-local-raised\)/);
    expect(css).toMatch(/data-world-slot="back"\] \{[^}]*z-index: var\(--hub-layer-local-overlay\)/);
  });
});
