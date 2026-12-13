import { describe, expect, it, vi } from "vitest";

import { advanceMobileTravel, clampMobileTravel } from "./mobileSpring";

describe("mobile spring travel", () => {
  it("never runs past the open or closed edge", () => {
    expect(clampMobileTravel(240, 336, 280)).toBe(280);
    expect(clampMobileTravel(240, 336, 360)).toBe(336);
    expect(clampMobileTravel(240, 336, 210)).toBe(240);
    expect(clampMobileTravel(336, 0, -20)).toBe(0);
    expect(clampMobileTravel(336, 0, 20)).toBe(20);
    expect(clampMobileTravel(336, 0, 380)).toBe(336);
  });

  it("settles in one direction, without a rebound that opens or closes it again", () => {
    // Closing: 240 -> 80 -> 0, then the spring's rebound may not raise it again.
    expect(advanceMobileTravel(240, 0, 240, 120)).toBe(120);
    expect(advanceMobileTravel(240, 0, 120, -8)).toBe(0);
    expect(advanceMobileTravel(240, 0, 0, 12)).toBe(0);
    // Opening: the same, upwards.
    expect(advanceMobileTravel(0, 240, 0, 180)).toBe(180);
    expect(advanceMobileTravel(0, 240, 180, 300)).toBe(240);
    expect(advanceMobileTravel(0, 240, 240, 228)).toBe(240);
  });
});

it("has a single drawer owner with no geometry reads during spring or drag paints", async () => {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  const hook = readFileSync(new URL("./useMobileDrawer.ts", import.meta.url), "utf8");
  const css = readFileSync(new URL("./mobileShell.css", import.meta.url), "utf8");
  const paint = hook.slice(hook.indexOf("function paint("), hook.indexOf("function settle("));
  expect(paint).toContain("style.transform");
  expect(paint).toContain("style.opacity");
  expect(paint).not.toMatch(/getBoundingClientRect|getComputedStyle|offsetWidth|clientWidth|setSide/);
  expect(css).not.toMatch(/\.mobile-drawer(?:-scrim)?\s*\{[^}]*transition:/);
});
