import { describe, expect, it } from "vitest";

import { LOOK_IDS } from "./experiences";
import { requestedIconLook } from "./appIconSync";

describe("app icon sync", () => {
  it("maps every look id to its own icon on desktop", () => {
    expect(LOOK_IDS).toHaveLength(10);
    for (const look of LOOK_IDS) {
      expect(requestedIconLook(look, false, false)).toBe(look);
      expect(requestedIconLook(look, false, true)).toBe(look);
    }
    expect(new Set(LOOK_IDS).size).toBe(10);
  });

  it("follows the look on mobile only while the switch is on", () => {
    for (const look of LOOK_IDS) {
      expect(requestedIconLook(look, true, true)).toBe(look);
      expect(requestedIconLook(look, true, false)).toBeNull();
    }
  });
});
