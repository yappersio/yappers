import { describe, expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const overlays = readFileSync(new URL("../../../styles/components/overlays.css", import.meta.url), "utf8");
const calls = readFileSync(new URL("../../../features/calls/call-media.css", import.meta.url), "utf8");
const horizon = readFileSync(new URL("../../../styles/skins/shell-horizon.css", import.meta.url), "utf8");

describe("animated surfaces", () => {
  it.each([
    [".hub-scope-dialog.hub-part-backdrop"],
    [".hub-scope-dialog.hub-part-content"],
    ['.hub-scope-sheet.hub-part-content[data-presentation="overlay"]'],
    [".hub-scope-toast.hub-part-root"],
    [".call-expansion-inner"],
    [".hub-scope-switcher.hub-part-entry[data-arc]"],
  ])("keeps %s transitions on the compositor", (selector) => {
    const css = selector.startsWith(".call-") ? calls : selector.includes("[data-arc]") ? horizon : overlays;
    const rule = css.replace(/^[ \t]+/gm, "").split("\n" + selector + " {")[1]?.split("}")[0];
    const transition = rule?.match(/\btransition\s*:\s*([^;]+);/)?.[1];
    expect(transition).toBeDefined();
    for (const part of transition!.split(",")) {
      expect(part.trim().split(/\s+/)[0]).toMatch(/^(transform|opacity)$/);
    }
  });
});
