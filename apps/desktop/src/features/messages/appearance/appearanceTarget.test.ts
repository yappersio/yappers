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
  it("resolves defaults, Canvas, and sparse panel inheritance", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.canvasOrder = ["canvas-a"];
    document.messages.canvases["canvas-a"] = {
      name: "Alpha",
      focusedPanelId: "panel-a",
      appearance: {
        ...document.messages.defaults.appearance,
        material: "soft-glass",
      },
      root: { type: "panel", instanceId: "panel-a" },
      panels: {
        "panel-a": {
          kind: "private-conversation",
          source: { type: "contact", accountId: "peer-a" },
          appearanceOverrides: { panelRadius: 8 },
        },
      },
    };
    const target = {
      scope: "panel" as const,
      accountId: "account-a",
      canvasId: "canvas-a",
      panelId: "panel-a",
    };
    expect(readAppearanceLayer(document, target)).toEqual({ panelRadius: 8 });
    expect(resolveAppearanceTarget(document, target)).toMatchObject({
      material: "soft-glass",
      panelRadius: 8,
    });
  });

  it("derives only values that differ from inherited Canvas style", () => {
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
      surfaceOpacity: defaults.surfaceOpacity,
      background: { kind: "none" as const },
      material: defaults.material,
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
    expect(sameAppearanceLayer({}, { material: "solid" })).toBe(false);
  });
});
