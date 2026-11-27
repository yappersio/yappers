import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { StickerTab } from "./StickerTab";

function render(): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={[{ pathname: "/messages", state: { accountId: "a".repeat(64) } }]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <StickerTab />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("StickerTab", () => {
  it("offers adding and managing stickers, with the built-in packs before any of the person's own", () => {
    const html = render();
    expect(html).toContain("Add sticker");
    // "Manage stickers" links to Settings -> Stickers; the old in-picker manager is gone.
    expect(html).toContain("Manage stickers");
    expect(html).not.toContain('role="dialog"');
    expect(html).toContain("role=\"grid\"");
    // The bundled packs fill an empty tab: no "No stickers yet." and no empty personal grid.
    expect(html).toContain("Test dots (placeholder)");
    expect(html).toContain('aria-label="Bounce, Sticker"');
    expect(html).not.toContain("No stickers yet.");
    expect(html).not.toContain('data-part="sticker-grid"');
  });
});

describe("ScopedStickerPackSettings", () => {
  it("lists the Space pack with remove for a manage_expressions holder, and says so to anyone else", async () => {
    const { ScopedStickerPackSettings } = await import("../scopedSpaces/ScopedStickerPackSettings");
    const item = {
      messageId: "m".repeat(64), createOperationId: "c".repeat(64), originOperationId: "o".repeat(64),
      title: "Wave", width: 96, height: 96, stickerId: "s".repeat(64), createdAtMs: 1,
    };
    const manager = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedStickerPackSettings spaceId="space-1" canManageExpressions canManageChannels
          initialPack={{ enabled: true, maxItems: 120, items: [item] }} />
      </I18nProvider>,
    );
    expect(manager).toContain("Space pack");
    expect(manager).toContain('aria-label="Remove from Space: Wave"');
    const reader = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedStickerPackSettings spaceId="space-1" canManageExpressions={false} canManageChannels={false}
          initialPack={{ enabled: false, maxItems: 120, items: [] }} />
      </I18nProvider>,
    );
    expect(reader).toContain("This Space hasn&#x27;t enabled stickers yet.");
    expect(reader).toContain("You need the Manage expressions permission.");
    expect(reader).not.toContain("Remove from Space");
  });
});
