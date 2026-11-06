import { describe, expect, it } from "vitest";

import { createDefaultAppearance } from "../../../state/layout/appearanceSchema";
import {
  applyReadabilityGuard,
  resolveAppearance,
} from "./appearanceResolver";

describe("Messages appearance resolution", () => {
  it("inherits absent fields and applies explicit overrides", () => {
    const canvas = {
      ...createDefaultAppearance(),
      incomingBubbleSurface: "soft" as const,
    };
    expect(
      resolveAppearance(canvas, {
        outgoingBubbleSurface: "accent",
        bubbleRadius: 8,
      }),
    ).toMatchObject({
      incomingBubbleSurface: "soft",
      outgoingBubbleSurface: "accent",
      bubbleRadius: 8,
    });
    expect(resolveAppearance(canvas, {})).toEqual(canvas);
  });

  it("strengthens an unsafe image's dim without mutating input", () => {
    const image = {
      ...createDefaultAppearance(),
      background: {
        kind: "managed-image" as const,
        assetId: "asset-a",
        fit: "cover" as const,
        positionX: 0.5,
        positionY: 0.5,
        dim: 0,
        blur: 0,
        tint: "none" as const,
      },
    };
    const guarded = applyReadabilityGuard(image);
    expect(guarded.background).toMatchObject({ dim: 0.55 });
    expect(image.background.dim).toBe(0);
    const plain = createDefaultAppearance();
    expect(applyReadabilityGuard(plain)).toBe(plain);
  });
});
