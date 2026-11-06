import { describe, expect, it } from "vitest";

import { createDefaultAppearance, parseAppearance } from "./appearanceSchema";

describe("Messages appearance keys", () => {
  it("refuses keys the current layer does not have", () => {
    expect(parseAppearance({ ...createDefaultAppearance(), glow: 1 }, false, new Set())).toBeNull();
    expect(parseAppearance({ surfaceOpacity: 0.5, bubbleRadius: 8 }, true, new Set())).toBeNull();
    expect(parseAppearance({ frameTint: "accent" }, true, new Set())).toBeNull();
  });
});
