import { expect, it } from "vitest";

import designNote from "../../../../docs/design/webxdc-catalog.md?raw";
import { presentCommandError } from "./commandErrors";

// The confirm notice and the design note must name every request yappers.io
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

it("the design note documents the app and icon requests", () => {
  const text = designNote.replace(/\s+/g, " ");
  expect(text).toContain("download GET uses the signed app `url`");
  expect(text).toContain("every icon path displayed");
  expect(text).toContain("Nothing about the account, the chat or the instance is sent");
  expect(text).not.toContain(
    "Nothing about the account, the chat, the instance or the chosen app is sent",
  );
});
