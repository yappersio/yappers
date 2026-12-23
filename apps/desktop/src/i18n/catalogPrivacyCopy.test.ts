import { expect, it } from "vitest";

import { presentCommandError } from "./commandErrors";

// The confirm notice must name every request yappers.io
// can see: the fixed catalog, the chosen Yapp download and any hotlinked icon.
it("the catalog privacy notice names the Yapp download and its URLs", () => {
  const english = presentCommandError("en", "webxdc_catalog_privacy_required").message;
  expect(english.toLowerCase()).toContain("yapp");
  expect(english.toLowerCase()).toContain("url");
  expect(english).toContain("yappers.io");
  const turkish = presentCommandError("tr", "webxdc_catalog_privacy_required").message;
  expect(turkish.toLowerCase()).toContain("yapp");
  expect(turkish.toLowerCase()).toContain("adres");
});
