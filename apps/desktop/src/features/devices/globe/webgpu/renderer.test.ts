import { describe, expect, it } from "vitest";

import { ORBIT_FAMILY } from "../../../../shared/theme/orbitStyle";
import { maxOrbitDpr } from "./renderer";

describe("maxOrbitDpr", () => {
  it("lets only Threshold's per-device-pixel dot grid render up to 2x", () => {
    expect(maxOrbitDpr(ORBIT_FAMILY.terminal)).toBe(2);
    expect(maxOrbitDpr(ORBIT_FAMILY.sky)).toBe(1.6);
    expect(maxOrbitDpr(ORBIT_FAMILY.night)).toBe(1.6);
  });
});
