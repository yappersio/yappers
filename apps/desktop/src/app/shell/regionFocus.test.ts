import { describe, expect, it } from "vitest";

import { REGION_ORDER, nextRegion } from "./regionFocus";

describe("region focus cycle", () => {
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
