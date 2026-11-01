import { describe, expect, it } from "vitest";

import { LOOK_IDS } from "../../theme/experiences";
import { backdropGroups } from "./catalogChoices";
import { CATALOG_IDS, LOOK_DEFAULT_IMAGE } from "./catalogModel";

describe("backdrop gallery sections", () => {
  it("offers every catalog image exactly once in every look, the look's own set first with its default", () => {
    for (const look of LOOK_IDS) {
      const groups = backdropGroups(look);
      const keys = groups.flatMap((group) => group.choices.map((choice) => choice.key));
      expect(keys).toHaveLength(CATALOG_IDS.length);
      expect(new Set(keys)).toEqual(new Set(CATALOG_IDS));
      expect(groups[0].section).toBe("look");
      expect(groups[0].choices[0].key).toBe(LOOK_DEFAULT_IMAGE[look]);
      expect(groups.at(-1)?.section).toBe("shared");
      expect(groups.map((group) => group.section)).toHaveLength(8);
    }
  });

  it("names the other sets in experience order and leaves the look's own set out of them", () => {
    expect(backdropGroups("night-dark").map((group) => group.section))
      .toEqual(["look", "sky", "lens", "horizon", "pixel", "relay", "terminal", "shared"]);
    expect(backdropGroups("night-dark")[0].choices.every((choice) => choice.image.set === "night")).toBe(true);
  });

  it("puts the active scheme's shared abstracts first", () => {
    const light = backdropGroups("sky-light").at(-1)!.choices.map((choice) => choice.image.ordinal);
    const dark = backdropGroups("sky-dark").at(-1)!.choices.map((choice) => choice.image.ordinal);
    expect(light.slice(0, 8)).toEqual([13, 14, 15, 16, 17, 18, 19, 20]);
    expect(dark.slice(0, 12)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
  });
});
