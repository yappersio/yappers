import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { StickerManagerDialog, StickerTab } from "./StickerTab";

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <StickerTab />
    </I18nProvider>,
  );
}

describe("StickerTab", () => {
  it("offers adding and managing stickers, with the built-in packs before any of the person's own", () => {
    const html = render();
    expect(html).toContain("Add sticker");
    expect(html).toContain("Manage stickers");
    expect(html).toContain("role=\"grid\"");
    // The bundled packs fill an empty tab: no "No stickers yet." and no empty personal grid.
    expect(html).toContain("Test dots (placeholder)");
    expect(html).toContain('aria-label="Bounce, Sticker"');
    expect(html).not.toContain("No stickers yet.");
    expect(html).not.toContain('data-part="sticker-grid"');
  });
});

describe("StickerManagerDialog", () => {
  it("shows a personal sticker's Name field and its Add to Space pack button apart from its tile", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <StickerManagerDialog
          open
          portal={false}
          onClose={() => {}}
          personal={[
            { id: "s1", title: "Waving crab", width: 96, height: 96, encodedBytes: 1_024, createdAtMs: 0, keywords: [] },
          ]}
          favourites={[]}
          space={{ spaceId: "space-1", canManageExpressions: true, canManageChannels: true }}
          pack={{ enabled: true, maxItems: 120, items: [] }}
          onImport={() => {}}
          onDelete={() => {}}
          onRename={() => {}}
          onFavourite={() => {}}
          onAddToSpace={() => {}}
          onRemoveFromSpace={() => {}}
        />
      </I18nProvider>,
    );
    expect(byRole(html, "textbox", "Name")?.attrs.value).toBe("Waving crab");
    expect(byRole(html, "button", "Add to Space pack")).not.toBeNull();
    // The entry holds the tile, then the field and the button in flow, never over the tile.
    expect(html).toMatch(/hub-expression-sticker-entry"><div class="hub-expression-sticker-tile">/);
  });
});
