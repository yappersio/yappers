import { describe, expect, it } from "vitest";

import { DEFAULT_APPEARANCE, parseAppearance } from "./appearanceSchema";

describe("parseAppearance", () => {
  it("accepts the defaults and a fully changed document", () => {
    expect(parseAppearance(structuredClone(DEFAULT_APPEARANCE))).toEqual(DEFAULT_APPEARANCE);
    const changed = {
      version: 1,
      selection: { kind: "fixed", look: "pixel-dark" },
      schemePreference: "dark",
      material: "solid",
      motion: "reduced",
      portals: "off",
      ambient: "off",
      density: "compact",
      autoTuned: { material: true, ambient: true },
      pickedAt: 1_758_800_000_000,
    };
    expect(parseAppearance(changed)).toEqual(changed);
    expect(parseAppearance(JSON.parse(JSON.stringify(changed)))).toEqual(changed);
  });

  it("the first-run default is Open Sky following the system's light and dark mode", () => {
    expect(DEFAULT_APPEARANCE.selection).toEqual({ kind: "auto", day: "sky-light", night: "sky-dark" });
    expect(DEFAULT_APPEARANCE.schemePreference).toBe("system");
    expect(DEFAULT_APPEARANCE.pickedAt).toBeNull();
  });

  it.each([
    ["an unknown key", { ...DEFAULT_APPEARANCE, extra: 1 }],
    ["a missing key", { ...DEFAULT_APPEARANCE, ambient: undefined }],
    ["an unknown look", { ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "sky-dusk" } }],
    ["an unknown selection kind", { ...DEFAULT_APPEARANCE, selection: { kind: "timed", look: "sky-light" } }],
    ["a selection with extra keys", { ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "sky-light", night: "night-dark" } }],
        ["a version 0 document", { ...DEFAULT_APPEARANCE, version: 0 }],
    ["a version 2 document", { ...DEFAULT_APPEARANCE, version: 2 }],
    ["a version 99 document", { ...DEFAULT_APPEARANCE, version: 99 }],
    ["a wrong enum", { ...DEFAULT_APPEARANCE, material: "clear" }],
    ["a legacy relayLabels key", { ...DEFAULT_APPEARANCE, relayLabels: "on" }],
    ["a legacy terminalColors key", { ...DEFAULT_APPEARANCE, terminalColors: { ink: "#000000", paper: "#ffffff" } }],
    ["autoTuned with a string", { ...DEFAULT_APPEARANCE, autoTuned: { material: "yes", ambient: false } }],
    ["a NaN pickedAt", { ...DEFAULT_APPEARANCE, pickedAt: Number.NaN }],
    ["an array", []],
    ["null", null],
  ])("rejects %s", (_name, input) => {
    expect(parseAppearance(input)).toBeNull();
  });

});
