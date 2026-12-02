import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { WebxdcCatalog, WebxdcCatalogApp } from "../../bridge/webxdcBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { formatBytes } from "../../i18n/format";
import { I18nProvider } from "../../i18n/I18nProvider";

import { YappPickerView, type YappPickerModel } from "./YappPicker";

const OFFICIAL = { id: "e".repeat(64), name: "Checklist", description: "A shared list", fileName: "checklist.xdc", size: 62_743 };
const MINE = {
  id: "f".repeat(64), name: "Sticky board", description: null, fileName: "board.xdc", size: 23_110,
  version: null, source: { kind: "file" as const }, addedAtMs: 1,
};
const CATALOG: WebxdcCatalog = {
  apps: [{
    id: "org.yappers.checklist",
    name: { en: "Checklist", tr: "Yapılacaklar" },
    description: { en: "A shared list", tr: "Ortak liste" },
    version: "1.0.0",
    sha256: "a".repeat(64),
    size: 62_743,
    licence: "MIT",
    source: "https://github.com/yappers/yappers-apps",
    minApi: 1,
    supported: true,
  }],
  catalogSha256: "b".repeat(64),
  keyFingerprint: "c".repeat(64),
};
const CATALOG_APP: WebxdcCatalogApp = CATALOG.apps[0];

function model(overrides: Partial<YappPickerModel> = {}): YappPickerModel {
  return {
    text: enCatalog.webxdc,
    yapps: { official: [OFFICIAL], yapps: [MINE] },
    step: { kind: "sources" },
    busy: false,
    error: null,
    catalogText: (value) => value.en,
    bytes: (value) => formatBytes(value, "en", enCatalog.common.units),
    pickOfficial: vi.fn(async () => {}),
    pickMine: vi.fn(async () => {}),
    update: vi.fn(async () => {}),
    remove: vi.fn(async () => {}),
    pickFile: vi.fn(async () => {}),
    openCatalog: vi.fn(),
    confirmPrivacy: vi.fn(),
    closeCatalog: vi.fn(),
    openApp: vi.fn(),
    backToList: vi.fn(),
    addCatalog: vi.fn(async () => {}),
    ...overrides,
  };
}

function render(input: YappPickerModel, {
  selected = null,
  columns = true,
  addLabel,
  locale = "en",
}: {
  selected?: Parameters<typeof YappPickerView>[0]["selected"];
  columns?: boolean;
  addLabel?: string;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <YappPickerView model={input} selected={selected} columns={columns} addLabel={addLabel} />
    </I18nProvider>,
  );
}

describe("YappPickerView", () => {
  it("shows the catalog column and the file column, with both sources", () => {
    const html = render(model());
    expect(html).toContain("Pick from the catalog");
    expect(html).toContain("Your .xdc file");
    expect(html).toContain('data-layout="columns"');
    expect(html).toContain("Official");
    expect(html).toContain("Checklist");
    expect(html).toContain("My Yapps");
    expect(html).toContain("Sticky board");
    expect(html).toContain("Browse the catalog");
    expect(html).toContain("An app file you already have");
    expect(html).toContain("or drop a .xdc file here");
    expect(html).toContain("Choose a .xdc file");
  });

  it("holds the source geometry with skeleton rows while My Yapps loads", () => {
    const html = render(model({ yapps: null }));
    expect(html).toContain('aria-busy="true"');
    expect(html).toContain('data-state="loading"');
    expect(html).toContain('data-part="skeleton-row"');
    expect(html).toContain("Checking the catalog");
    expect(html).toContain("Official");
    expect(html).toContain("My Yapps");
    expect(html).toContain("Add more");
  });

  it("marks the chosen official Yapp and names it above the columns", () => {
    const html = render(model(), {
      selected: {
        key: `official:${OFFICIAL.id}`,
        name: OFFICIAL.name,
        fileName: OFFICIAL.fileName,
        bytes: Uint8Array.of(1),
        catalog: null,
      },
    });
    expect(html).toContain("Checklist selected");
    expect(html).toMatch(/aria-label="Choose Checklist"[^>]*aria-pressed="true"/);
    expect(html).toMatch(/data-state="selected"/);
  });

  it("shows the signed catalog's GitHub notice before the list", () => {
    const html = render(model({ step: { kind: "privacy" } }));
    expect(html).toContain("Open the app catalog?");
    expect(html).toContain("yappers.io will see your IP address");
    expect(html).toContain("Open catalog");
  });

  it("shows the catalog list and one app's signed details", () => {
    const list = render(model({ step: { kind: "list", catalog: CATALOG } }));
    expect(list).toContain("App catalog");
    expect(list).toContain("Checklist");
    expect(list).toContain("A shared list");

    const details = render(model({ step: { kind: "details", catalog: CATALOG, app: CATALOG_APP } }), {
      addLabel: "Use this Yapp",
    });
    expect(details).toContain("Checksum");
    expect(details).toContain("a".repeat(64));
    expect(details).toContain("Use this Yapp");
  });

  it("speaks Turkish", () => {
    const html = render(model({
      text: trCatalog.webxdc,
      catalogText: (value) => value.tr ?? value.en,
      bytes: (value) => formatBytes(value, "tr", trCatalog.common.units),
    }), { locale: "tr" });
    expect(html).toContain("Katalogdan seç");
    expect(html).toContain(".xdc dosyan");
    expect(html).toContain("Daha fazla ekle");
    expect(html).not.toContain("Pick from the catalog");
  });
});
