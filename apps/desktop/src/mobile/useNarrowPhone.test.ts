import { describe, expect, it } from "vitest";

import { NARROW_PHONE_QUERY } from "./useNarrowPhone";

describe("the narrow phone breakpoint", () => {
  it("moves the least important bar tools into a menu below 360 px, so a 360 px phone keeps them all in the bar", () => {
    expect(NARROW_PHONE_QUERY).toBe("(max-width: 359px)");
  });
});
