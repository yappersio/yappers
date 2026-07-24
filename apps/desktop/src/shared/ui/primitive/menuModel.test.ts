import { describe, expect, it } from "vitest";

import {
  edgeEnabledMenuIndex,
  nextEnabledMenuIndex,
} from "./menuModel";

describe("menu keyboard selection", () => {
  const items = [{}, { disabled: true }, {}];

  it("wraps and skips disabled items", () => {
    expect(nextEnabledMenuIndex(items, 0, 1)).toBe(2);
    expect(nextEnabledMenuIndex(items, 2, 1)).toBe(0);
    expect(nextEnabledMenuIndex(items, 0, -1)).toBe(2);
  });

  it("finds enabled edges and handles an empty menu", () => {
    expect(edgeEnabledMenuIndex(items, "first")).toBe(0);
    expect(edgeEnabledMenuIndex(items, "last")).toBe(2);
    expect(nextEnabledMenuIndex([], 0, 1)).toBe(-1);
  });
});
