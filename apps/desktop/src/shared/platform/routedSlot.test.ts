import { describe, expect, it } from "vitest";

import { isRoutedSlot } from "./routedSlot";

describe("a routed slot", () => {
  it("is 16 lowercase hex characters", () => {
    expect(isRoutedSlot("0123456789abcdef")).toBe(true);
    expect(isRoutedSlot("0123456789ABCDEF")).toBe(false);
    expect(isRoutedSlot("0123456789abcde")).toBe(false);
    expect(isRoutedSlot("../0123456789abc")).toBe(false);
    expect(isRoutedSlot("")).toBe(false);
    expect(isRoutedSlot(null)).toBe(false);
  });
});
