import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { STICKER_GUIDE_URL } from "../../shared/links/externalLinks";
import type { Confirm, ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/useConfirm";
import { createLinkOpener } from "../messageBody/linkOpen";
import { AddPackDialog } from "./AddPackDialog";
import { spaceStickerSections, StickerTab } from "./StickerTab";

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
  it("shares favourite actions with accessible Space tiles only", () => {
    const pick = vi.fn(), toggle = vi.fn();
    const items = [{ messageId: "msg", createOperationId: "op", title: "Dove" }];
    const favourite = ["space:room:msg"];
    const result = spaceStickerSections("room", items, favourite, toggle, pick);
    expect(result.favourites.map(tile => tile.title)).toEqual(["Dove"]);
    result.favourites[0]!.onPick();
    expect(pick).toHaveBeenCalledWith({ kind: "space", packItem: "op", title: "Dove" });
    result.favourites[0]!.onFavourite?.();
    expect(toggle).toHaveBeenCalledWith("space:room:msg");
    expect(spaceStickerSections("other", items, favourite, toggle, pick).favourites).toEqual([]);
    expect(spaceStickerSections("room", [], favourite, toggle, pick).favourites).toEqual([]);
  });
  it("offers adding and managing stickers, with the built-in packs before any of the person's own", () => {
    const html = render();
    expect(html).toContain("Add sticker");
    // The pack row ends with a tile that opens the person's own pack flow.
    expect(html).toContain("Add your pack");
    // "Manage stickers" links to Settings -> Stickers; the old in-picker manager is gone.
    expect(html).toContain("Manage stickers");
    expect(html).not.toContain('role="dialog"');
    // The grid is a labelled list of items: no grid role without row wrappers.
    expect(html).toContain('role="list"');
    expect(html).toContain('role="listitem"');
    expect(html).not.toContain('role="grid"');
    expect(html).not.toContain('role="gridcell"');
    // The bundled packs fill an empty tab: no "No stickers yet." and no empty personal grid.
    expect(html).toContain("Yapper");
    expect(html).toContain('aria-label="Angry, Sticker"');
    expect(html).not.toContain("No stickers yet.");
    expect(html).not.toContain('data-part="sticker-grid"');
  });
});

describe("Add your pack", () => {
  it("offers the two existing personal-pack flows", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <AddPackDialog
          open
          portal={false}
          onClose={() => {}}
          onAddSticker={() => {}}
          onImport={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("Add your pack");
    expect(html).toContain("Make a pack with your own stickers, or import one from a file or a link.");
    expect(html).toContain("Add sticker");
    expect(html).toContain("Import pack from file");
    expect(html).toContain("Import pack from link");
  });

  it("puts Browse packs beside the two personal-pack flows when the catalog is offered", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <AddPackDialog
          open
          portal={false}
          onClose={() => {}}
          onAddSticker={() => {}}
          onImport={() => {}}
          onBrowsePacks={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("Browse packs");
    expect(html).toContain("Add sticker");
    expect(html).toContain("Import pack from link");
  });
});

describe("Sticker guide", () => {
  it("opens the guide through the external-link confirmation", async () => {
    const asked: ConfirmRequest<unknown>[] = [];
    const confirm = (async (request: ConfirmRequest<unknown>) => {
      asked.push(request);
      await request.action?.(new AbortController().signal);
      return { status: "confirmed" } as ConfirmResult<unknown>;
    }) as Confirm;
    const open = vi.fn(async () => {});
    const opener = createLinkOpener({
      accountId: "a".repeat(64),
      isTrusted: () => false,
      trust: () => {},
      open,
      confirm,
      text: enCatalog.messageBody.link,
      failed: () => {},
    });
    await expect(opener(STICKER_GUIDE_URL, STICKER_GUIDE_URL)).resolves.toBe("opened");
    expect(asked[0]?.title).toBe("Open this link?");
    expect(open).toHaveBeenCalledWith("https://yappers.io/stickers");
  });
});

describe("Settings -> Stickers", () => {
  it("offers the same sticker-pack guide entry", async () => {
    const { SettingsStickersSection } = await import("../settings/SettingsStickersSection");
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={[{ pathname: "/settings", state: { accountId: "a".repeat(64) } }]}>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <SettingsStickersSection />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toContain("How to make a sticker pack");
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
