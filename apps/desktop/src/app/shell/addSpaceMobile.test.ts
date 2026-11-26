import { describe, expect, it, vi } from "vitest";

import { sheetSwipeDismisses } from "../../shared/ui/overlay/useSheetSwipe";

import { runAddSpaceChoice } from "./addSpaceFlow";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const MOBILE = readFileSync(new URL("../../mobile/MobileOverlays.css", import.meta.url), "utf8");

/** The declarations of every rule whose selector holds `selector`, comments left out. */
function rules(css: string, selector: string): string[] {
  const bare = css.replace(/\/\*[\s\S]*?\*\//gu, "");
  return [...bare.matchAll(/([^{}]+)\{([^{}]*)\}/gu)]
    .filter((rule) => rule[1].replace(/\s+/gu, " ").includes(selector))
    .map((rule) => rule[2].replace(/\s+/gu, " ").trim());
}

describe("the phone's Add a Space sheet", () => {
  it("is a bottom sheet between 70 and 80 percent of the viewport", () => {
    const body = rules(MOBILE, ".hub-scope-dialog.hub-part-content[data-add-space]").join(" ");
    expect(body).toContain("block-size: calc(var(--hub-mobile-viewport-height, 100dvh) * 0.76)");
    expect(rules(MOBILE, ".hub-scope-dialog.hub-part-positioner:has(> [data-add-space])").join(" "))
      .toContain("align-items: end");
  });

  it("splits the two choices vertically, each filling half the sheet", () => {
    const choices = rules(MOBILE, ".hub-dock-add-choices").join(" ");
    expect(choices).toContain("grid-template-columns: minmax(0, 1fr)");
    expect(choices).toContain("grid-template-rows: repeat(2, minmax(0, 1fr))");
    expect(rules(MOBILE, ".hub-dock-add-choice").join(" ")).toContain("block-size: 100%");
    expect(rules(MOBILE, ".hub-dock-add-choice-icon").join(" ")).toContain("grid-row: 1 / span 2");
  });

  it("dismisses by a downward pull on the header", () => {
    expect(rules(MOBILE, ".hub-scope-dialog.hub-part-content[data-sheet-swipe]").join(" "))
      .toContain("translate: 0 var(--hub-sheet-offset, 0px)");
    expect(sheetSwipeDismisses(120, 0)).toBe(true);
    expect(sheetSwipeDismisses(40, 0.8)).toBe(true);
    expect(sheetSwipeDismisses(40, 0.2)).toBe(false);
    expect(sheetSwipeDismisses(20, 2)).toBe(false);
  });

  it("sends each choice to its existing flow", () => {
    const handlers = { create: vi.fn(), join: vi.fn() };
    runAddSpaceChoice("create", handlers);
    expect(handlers.create).toHaveBeenCalledTimes(1);
    expect(handlers.join).not.toHaveBeenCalled();
    runAddSpaceChoice("join", handlers);
    expect(handlers.join).toHaveBeenCalledTimes(1);
  });
});
