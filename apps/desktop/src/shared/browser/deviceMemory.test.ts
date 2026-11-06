import { afterEach, describe, expect, it, vi } from "vitest";

import { deviceMemory, memoryScaledBudget } from "./deviceMemory";

afterEach(() => vi.unstubAllGlobals());

describe("memory-scaled cache budgets", () => {
  it("keeps the whole budget where the memory is unknown or at least 8 GiB", () => {
    expect(memoryScaledBudget(64, null)).toBe(64);
    expect(memoryScaledBudget(64, 8)).toBe(64);
    expect(memoryScaledBudget(64, 16)).toBe(64);
  });

  it("scales the budget with the memory, never under a quarter of it", () => {
    expect(memoryScaledBudget(64, 4)).toBe(32);
    expect(memoryScaledBudget(64, 2)).toBe(16);
    expect(memoryScaledBudget(64, 1)).toBe(16);
    expect(memoryScaledBudget(64, 0.5)).toBe(16);
  });

  it("reads navigator.deviceMemory only when the browser reports a positive number", () => {
    vi.stubGlobal("navigator", { deviceMemory: 4 });
    expect(deviceMemory()).toBe(4);
    vi.stubGlobal("navigator", {});
    expect(deviceMemory()).toBeNull();
    vi.stubGlobal("navigator", { deviceMemory: 0 });
    expect(deviceMemory()).toBeNull();
  });
});
