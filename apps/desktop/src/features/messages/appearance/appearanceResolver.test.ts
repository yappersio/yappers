import { describe, expect, it } from "vitest";

import { createDefaultAppearance } from "../../../state/layout/appearanceSchema";
import {
  applyReadabilityGuard,
  resolveAppearance,
} from "./appearanceResolver";

describe("Messages appearance resolution", () => {
  it("inherits absent panel fields and applies explicit overrides", () => {
    const canvas = {
      ...createDefaultAppearance(),
      material: "soft-glass" as const,
      panelRadius: 20,
    };
    expect(
      resolveAppearance(canvas, {
        frameTint: "accent",
        bubbleRadius: 8,
      }),
    ).toMatchObject({
      material: "soft-glass",
      panelRadius: 20,
      frameTint: "accent",
      bubbleRadius: 8,
    });
    expect(resolveAppearance(canvas, {})).toEqual(canvas);
  });

  it("strengthens unsafe image and accent readability without mutating input", () => {
    const image = {
      ...createDefaultAppearance(),
      surfaceOpacity: 0.1,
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
    expect(guarded.surfaceOpacity).toBe(0.72);
    expect(guarded.background).toMatchObject({ dim: 0.25 });
    expect(image.surfaceOpacity).toBe(0.1);
    expect(image.background.dim).toBe(0);

    expect(
      applyReadabilityGuard({
        ...createDefaultAppearance(),
        surfaceOpacity: 0,
        background: { kind: "safe-color", token: "accent" },
      }).surfaceOpacity,
    ).toBe(0.82);
    expect(
      applyReadabilityGuard({
        ...createDefaultAppearance(),
        surfaceOpacity: 0,
      }).surfaceOpacity,
    ).toBe(0.72);
  });
});
