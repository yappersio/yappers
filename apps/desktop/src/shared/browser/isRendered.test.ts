import { afterEach, describe, expect, it, vi } from "vitest";

import { isRendered } from "./isRendered";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readdirSync, readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
  readdirSync(path: URL, options: { recursive: true; encoding: "utf8" }): string[];
};

/** An element on an engine without `checkVisibility` (WebKit before 17.4, Chrome before 105). */
function legacyElement(boxes: number): Element {
  return {
    checkVisibility: undefined,
    getClientRects: () => Array.from({ length: boxes }, () => ({})),
  } as unknown as Element;
}

function computedVisibility(visibility: string, opacity = "1") {
  const read = vi.fn(() => ({ visibility, opacity }));
  vi.stubGlobal("getComputedStyle", read);
  return read;
}

afterEach(() => vi.unstubAllGlobals());

describe("isRendered", () => {
  it("asks the engine's checkVisibility with the caller's options when it has one", () => {
    const checkVisibility = vi.fn(() => false);
    const element = { checkVisibility } as unknown as Element;
    expect(isRendered(element, { visibilityProperty: true })).toBe(false);
    expect(checkVisibility).toHaveBeenCalledWith({ visibilityProperty: true });
    expect(isRendered(element)).toBe(false);
    expect(checkVisibility).toHaveBeenLastCalledWith(undefined);
  });

  it("without checkVisibility, counts an element with a box as rendered", () => {
    const read = computedVisibility("hidden");
    expect(isRendered(legacyElement(1))).toBe(true);
    expect(isRendered(legacyElement(0))).toBe(false);
    expect(read).not.toHaveBeenCalled();
  });

  it("without checkVisibility, reads the computed visibility for visibilityProperty", () => {
    computedVisibility("visible");
    expect(isRendered(legacyElement(1), { visibilityProperty: true })).toBe(true);
    computedVisibility("hidden");
    expect(isRendered(legacyElement(1), { visibilityProperty: true })).toBe(false);
    computedVisibility("collapse");
    expect(isRendered(legacyElement(1), { visibilityProperty: true })).toBe(false);
    expect(isRendered(legacyElement(0), { visibilityProperty: true })).toBe(false);
    for (const [opacity, expected] of [["0", false], ["1", true]] as const) {
      computedVisibility("visible", opacity);
      expect(isRendered(legacyElement(1), { opacityProperty: true })).toBe(expected);
    }
  });

  it("without checkVisibility, never treats contentVisibilityAuto as skipping an element", () => {
    const read = computedVisibility("hidden");
    expect(isRendered(legacyElement(1), { contentVisibilityAuto: true })).toBe(true);
    expect(read).not.toHaveBeenCalled();
    expect(isRendered(legacyElement(1), { visibilityProperty: true, contentVisibilityAuto: true }))
      .toBe(false);
  });
});

describe("checkVisibility call sites", () => {
  it("calls checkVisibility only inside isRendered, so older WebViews never throw", () => {
    const src = new URL("../../", import.meta.url);
    const files = readdirSync(src, { recursive: true, encoding: "utf8" })
      .map((path) => path.replaceAll("\\", "/"))
      .filter((path) => /\.(?:ts|tsx|js|mjs)$/u.test(path) && !path.includes(".test."));
    expect(files.length).toBeGreaterThan(500);
    const direct = files.filter((path) => path !== "shared/browser/isRendered.ts" &&
      /\.checkVisibility\b/u.test(readFileSync(new URL(path, src), "utf8")));
    expect(direct).toEqual([]);
    // A synchronous scan of every source file: under the full suite's load it can pass 5 s.
  }, 30_000);
});
