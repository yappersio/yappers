import { describe, expect, it } from "vitest";

import { iconPickerMessages as en } from "../../../../i18n/catalogs/en/iconPicker";
import { iconPickerMessages as tr } from "../../../../i18n/catalogs/tr/iconPicker";
import curated from "./curated.json";
import { iconDisplayName } from "./displayName";

describe("localized icon display names", () => {
  it("covers every curated stable ID in both catalogs without changing vendor names", () => {
    const ids = curated.icons.map((icon) => icon.id).sort();
    expect(ids).toHaveLength(291);
    expect(Object.keys(en.names).sort()).toEqual(ids);
    expect(Object.keys(tr.names).sort()).toEqual(ids);
    for (const icon of curated.icons) {
      expect(iconDisplayName(icon.id, icon, en.names)).toBe(icon.name);
      const localized = iconDisplayName(icon.id, icon, tr.names);
      expect(localized.trim()).toBe(localized);
      expect(localized).not.toBe("");
    }
  });

  it("uses the localized name consistently and preserves custom and unknown IDs", () => {
    expect(iconDisplayName("open-book", { name: "Open book" }, tr.names)).toBe("Açık kitap");
    expect(iconDisplayName("custom-id", { name: "My icon" }, tr.names)).toBe("My icon");
    expect(iconDisplayName("unknown-id", null, tr.names)).toBe("unknown-id");
  });
});
