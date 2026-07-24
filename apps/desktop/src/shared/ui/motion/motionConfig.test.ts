import { describe, expect, it } from "vitest";

import {
  hubRevealAnimation,
  hubShellHandoffAnimation,
} from "./motionConfig";

describe("shared motion fallback", () => {
  it("removes spatial travel when reduced motion is active", () => {
    expect(hubRevealAnimation(true)).toEqual({
      initial: { opacity: 0 },
      animate: { opacity: 1 },
      exit: { opacity: 0 },
    });
  });

  it("keeps bounded travel for normal presentation motion", () => {
    expect(hubRevealAnimation(false).initial).toEqual({ opacity: 0, y: 8 });
  });

  it("keeps the product shell visible and static with reduced motion", () => {
    expect(hubShellHandoffAnimation(true)).toEqual({
      initial: { opacity: 1 },
      animate: { opacity: 1 },
    });
  });

  it("uses only bounded entry motion for the product shell", () => {
    expect(hubShellHandoffAnimation(false)).toEqual({
      initial: { opacity: 0.96, y: 6 },
      animate: { opacity: 1, y: 0 },
    });
  });
});
