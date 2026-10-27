import { expect, it } from "vitest";
import { SwitcherFitMemory } from "./switcherFitModel";
import { verticalNavCapacity } from "./useVerticalNavFit";
it("degrades names before scrolling icons, and remembers the richer budgets", () => {
  const fit = new SwitcherFitMemory();
  expect(fit.measure(300, 200, false, 8)).toBe("short");
  expect(fit.measure(300, 80, false, 8)).toBe("icons");
  expect(fit.measure(300, 0, false, 8)).toBe("icons");
  expect(fit.measure(387, 0, false, 8)).toBe("icons");
  expect(fit.measure(400, 0, false, 8)).toBe("short");
  expect(fit.measure(520, 0, false, 8)).toBe("names");
});
it("a bounded caption cannot oscillate back to full names until content changes", () => {
  const fit = new SwitcherFitMemory();
  expect(fit.measure(500, 0, true, 8)).toBe("short");
  expect(fit.measure(900, 0, false, 8)).toBe("short");
  fit.reset();
  expect(fit.density).toBe("names");
});
it("the vertical rail only overflows when its full targets exceed the available height", () => {
  expect(verticalNavCapacity(420, 40, 4, 12, 8, 17)).toBe(8);
  expect(verticalNavCapacity(280, 40, 4, 12, 8, 17)).toBe(6);
});
