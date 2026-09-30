import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

// What a refused paste or drop says (test round 1, X4 and B4): the codes the backend's staging and
// dropping commands answer with, in the words of a channel's composer and of a conversation's.
const NEW_CODES = [
  "space_attachment_selection_full",
  "space_attachment_paste_too_large",
  "space_attachment_paste_invalid",
  "space_attachment_staging_unavailable",
] as const;

describe.each([
  ["English", enCatalog],
  ["Turkish", trCatalog],
])("the refusals of a pasted or dropped file (%s)", (_language, catalog) => {
  const generic = catalog.scopedSpaces.errorMessage("something_no_catalog_knows");

  it("each says its own reason, not the generic failure", () => {
    for (const code of NEW_CODES) {
      const message = catalog.scopedSpaces.errorMessage(code);
      expect(message, code).not.toBe(generic);
      expect(message.length, code).toBeGreaterThan(10);
    }
  });

  it("are the same words in a conversation's composer", () => {
    for (const code of NEW_CODES) {
      expect(catalog.dmFiles.errorMessage(code), code).toBe(catalog.scopedSpaces.errorMessage(code));
    }
  });

  it("differ from each other", () => {
    const messages = NEW_CODES.map((code) => catalog.scopedSpaces.errorMessage(code));
    expect(new Set(messages).size).toBe(NEW_CODES.length);
  });
});

describe("the wording of a full tray", () => {
  it("names the number of files a message can carry", () => {
    expect(enCatalog.scopedSpaces.errorMessage("space_attachment_selection_full")).toContain("8");
    expect(trCatalog.scopedSpaces.errorMessage("space_attachment_selection_full")).toContain("8");
  });
});
