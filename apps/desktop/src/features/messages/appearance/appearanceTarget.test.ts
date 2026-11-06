import { describe, expect, it } from "vitest";

import { createDefaultUiLayout } from "../../../state/layout/schema";
import {
  createDefaultAppearance,
  sameAppearanceLayer,
} from "../../../state/layout/appearanceSchema";
import { readAppearanceLayer, resolveAppearanceTarget } from "./appearanceTarget";

describe("appearance targets", () => {
  it("resolves the Canvas and defaults only for the matching account", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.canvas.appearance.outgoingBubbleSurface = "accent";
    const target = { scope: "canvas" as const, accountId: "account-a" };
    expect(readAppearanceLayer(document, target)).toEqual(document.messages.canvas.appearance);
    expect(resolveAppearanceTarget(document, target)?.outgoingBubbleSurface).toBe("accent");
    expect(readAppearanceLayer(document, { scope: "defaults", accountId: "account-a" })).toEqual(document.messages.defaults.appearance);
    expect(resolveAppearanceTarget(document, { ...target, accountId: "other" })).toBeNull();
  });

  it("compares canonical full and sparse layers without property-order coupling", () => {
    const defaults = createDefaultAppearance();
    const reordered = {
      bubbleRadius: defaults.bubbleRadius,
      outgoingBubbleSurface: defaults.outgoingBubbleSurface,
      incomingBubbleSurface: defaults.incomingBubbleSurface,
      background: { kind: "none" as const },
    };

    expect(sameAppearanceLayer(defaults, reordered)).toBe(true);
    expect(
      sameAppearanceLayer(
        { outgoingBubbleSurface: "accent", bubbleRadius: 8 },
        { bubbleRadius: 8, outgoingBubbleSurface: "accent" },
      ),
    ).toBe(true);
    expect(
      sameAppearanceLayer(
        { background: { kind: "safe-color", token: "accent" } },
        { background: { token: "accent", kind: "safe-color" } },
      ),
    ).toBe(true);
    expect(sameAppearanceLayer({}, { incomingBubbleSurface: "neutral" })).toBe(false);
  });
});
