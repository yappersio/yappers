import { describe, expect, it } from "vitest";

import { createDefaultAppearance, parseAppearance } from "./appearanceSchema";
import { createDefaultUiLayout, parseUiLayoutDocument } from "./schema";

describe("Messages appearance: retired keys (C23)", () => {
  it("reads an older full layer and drops its material and surface opacity", () => {
    const stored = { ...createDefaultAppearance(), material: "soft-glass", surfaceOpacity: 0.4 };
    expect(parseAppearance(stored, false, new Set())).toEqual(createDefaultAppearance());
  });

  it("reads an older sparse layer that held only retired keys as empty", () => {
    expect(parseAppearance({ material: "solid", surfaceOpacity: 1 }, true, new Set())).toEqual({});
    expect(parseAppearance({ surfaceOpacity: 0.5, panelRadius: 8 }, true, new Set())).toEqual({
      panelRadius: 8,
    });
  });

  it("still refuses keys no build ever wrote", () => {
    expect(parseAppearance({ ...createDefaultAppearance(), glow: 1 }, false, new Set())).toBeNull();
  });

  it("starts from a stored layout document that still carries the retired keys", () => {
    const document = createDefaultUiLayout("account-a");
    const stored = JSON.parse(JSON.stringify(document));
    stored.messages.defaults.appearance = {
      ...stored.messages.defaults.appearance,
      material: "soft-glass",
      surfaceOpacity: 0.3,
    };
    expect(parseUiLayoutDocument(stored, "account-a")).toEqual(document);
  });
});
