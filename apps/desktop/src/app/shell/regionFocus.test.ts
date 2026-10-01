import { describe, expect, it } from "vitest";

import { REGION_ORDER, focusRegionOf, nextRegion } from "./regionFocus";

describe("region focus cycle", () => {
  function region(name: string, parent: HTMLElement | null = null): HTMLElement {
    const element = {
      getAttribute: () => name,
      parentElement: parent,
      closest: (selector: string) => selector === "[data-region]" ? element : null,
    };
    return element as unknown as HTMLElement;
  }

  it("finds a portalled toolbar's logical stage past the stageHeader animation host", () => {
    const stage = region("stage");
    const header = region("stageHeader", stage);
    const toolbar = { closest: (selector: string) => selector === "[data-region]" ? header : null } as unknown as Element;
    expect(focusRegionOf(toolbar)).toBe("stage");
    expect(nextRegion(REGION_ORDER, focusRegionOf(toolbar), 1)).toBe("context");
  });

  it("finds navigation past nested animation markers and rejects markers without a logical region", () => {
    expect(focusRegionOf(region("navHeader", region("nav")))).toBe("nav");
    expect(focusRegionOf(region("stageHeader"))).toBeNull();
    expect(focusRegionOf(null)).toBeNull();
  });

  it("follows the DOM order of design-system 8.3 and wraps", () => {
    expect(nextRegion(REGION_ORDER, "banner", 1)).toBe("sysnav");
    expect(nextRegion(REGION_ORDER, "stage", 1)).toBe("context");
    expect(nextRegion(REGION_ORDER, "toasts", 1)).toBe("banner");
    expect(nextRegion(REGION_ORDER, "banner", -1)).toBe("toasts");
  });

  it("skips regions that are not on screen", () => {
    const withoutContext = REGION_ORDER.filter((name) => name !== "context" && name !== "toasts");
    expect(nextRegion(withoutContext, "stage", 1)).toBe("banner");
    expect(nextRegion(withoutContext, "banner", -1)).toBe("stage");
  });

  it("starts at an end from outside every region", () => {
    expect(nextRegion(REGION_ORDER, null, 1)).toBe("banner");
    expect(nextRegion(REGION_ORDER, null, -1)).toBe("toasts");
    expect(nextRegion([], null, 1)).toBeNull();
  });

  it("restarts from an end when the focused region just left the screen", () => {
    expect(nextRegion(["banner", "stage"], "context", 1)).toBe("banner");
  });
});
