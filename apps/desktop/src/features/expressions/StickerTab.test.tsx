import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { StickerTab } from "./StickerTab";

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <StickerTab />
    </I18nProvider>,
  );
}

describe("StickerTab", () => {
  it("offers adding and managing stickers with an empty pack", () => {
    const html = render();
    expect(html).toContain("Add sticker");
    expect(html).toContain("Manage stickers");
    expect(html).toContain("No stickers yet.");
    expect(html).toContain("role=\"grid\"");
  });
});
