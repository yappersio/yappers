import { describe, expect, it } from "vitest";

import { hubRevealAnimation } from "./motionConfig";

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
});
