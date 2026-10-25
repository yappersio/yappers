import { describe, expect, it } from "vitest";

import { createDefaultUiLayout } from "../../../state/layout/schema";
import {
  createDefaultAppearance,
  sameAppearanceLayer,
} from "../../../state/layout/appearanceSchema";
import {
  appearanceOverridesBetween,
  readAppearanceLayer,
  resolveAppearanceTarget,
} from "./appearanceTarget";

describe("appearance targets", () => {
  it("resolves Classic and defaults only for the matching account", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.classic.appearance.frameTint = "accent";
    const target = { scope: "classic" as const, accountId: "account-a" };
    expect(readAppearanceLayer(document, target)).toEqual(document.messages.classic.appearance);
    expect(resolveAppearanceTarget(document, target)?.frameTint).toBe("accent");
    expect(readAppearanceLayer(document, { scope: "defaults", accountId: "account-a" })).toEqual(document.messages.defaults.appearance);
    expect(resolveAppearanceTarget(document, { ...target, accountId: "other" })).toBeNull();
  });

  it("derives only values that differ from inherited appearance", () => {
    const inherited = createDefaultUiLayout("account-a").messages.defaults
      .appearance;
    expect(
      appearanceOverridesBetween(inherited, {
        ...inherited,
        frameTint: "accent",
      }),
    ).toEqual({ frameTint: "accent" });
    expect(appearanceOverridesBetween(inherited, inherited)).toEqual({});
  });

  it("compares canonical full and sparse layers without property-order coupling", () => {
    const defaults = createDefaultAppearance();
    const reordered = {
      bubbleRadius: defaults.bubbleRadius,
      outgoingBubbleSurface: defaults.outgoingBubbleSurface,
      incomingBubbleSurface: defaults.incomingBubbleSurface,
      panelRadius: defaults.panelRadius,
      frameTint: defaults.frameTint,
      frameStrength: defaults.frameStrength,
      background: { kind: "none" as const },
    };

    expect(sameAppearanceLayer(defaults, reordered)).toBe(true);
    expect(
      sameAppearanceLayer(
        { frameTint: "accent", panelRadius: 8 },
        { panelRadius: 8, frameTint: "accent" },
      ),
    ).toBe(true);
    expect(
      sameAppearanceLayer(
        { background: { kind: "safe-color", token: "canvas" } },
        { background: { token: "canvas", kind: "safe-color" } },
      ),
    ).toBe(true);
    expect(sameAppearanceLayer({}, { frameTint: "neutral" })).toBe(false);
  });
});
