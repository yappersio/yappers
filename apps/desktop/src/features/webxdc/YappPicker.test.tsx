import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import type { WebxdcCatalog, WebxdcCatalogApp } from "../../bridge/webxdcBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { formatBytes } from "../../i18n/format";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import {
  YappPicker,
  YappPickerView,
  type YappPickerModel,
  type YappPickerRecent,
  type YappPickerTab,
} from "./YappPicker";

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
    catalogUnavailable: false,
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
  tab = "official",
  addLabel,
  locale = "en",
  recent = null,
}: {
  selected?: Parameters<typeof YappPickerView>[0]["selected"];
  tab?: YappPickerTab;
  addLabel?: string;
  locale?: "en" | "tr";
  recent?: YappPickerRecent | null;
} = {}) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <YappPickerView model={input} selected={selected} initialTab={tab} addLabel={addLabel} recent={recent} />
      </I18nProvider>
    </MemoryRouter>,
  );
}

const RECENT: YappPickerRecent = { accountId: "a".repeat(64), close: () => {} };

describe("composer Yapp shortcuts", () => {
  it.each([["official", "Official"], ["mine", "My Yapps"], ["catalog", "Add"]] as const)(
    "starts %s on the matching tab", (source, label) => {
      const html = renderToStaticMarkup(
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <YappPicker selected={null} onPick={vi.fn()} source={source} />
        </I18nProvider>,
      );
      expect(byRole(html, "tab", label)?.attrs["aria-selected"]).toBe("true");
      expect(html.includes('data-part="catalog-pane"')).toBe(source === "catalog");
    },
  );
});

describe("YappPickerView", () => {
  it("shows a failed My Yapps request without a loading or empty list", () => {
    const html = render(model({ yapps: null, error: "Request failed" }), { tab: "mine" });
    expect(html).toContain('role="alert"');
    expect(html).toContain("Request failed");
    expect(html).not.toContain('data-state="loading"');
    expect(html).not.toContain('data-part="group-empty"');
  });

  it("shows three tabs and only the Official list at first", () => {
    const html = render(model());
    expect(html).toContain('role="tablist"');
    expect(html).toContain("Yapp sources");
    expect(html).toContain("Official");
    expect(html).toContain("My Yapps");
    expect(html).toContain(">Add<");
    expect(html).toContain("Checklist");
    expect(html).toContain("A shared list");
    expect(html).not.toContain("Sticky board");
    expect(html).not.toContain("Browse the catalog");
  });

  it("lists My Yapps on the Mine tab", () => {
    const html = render(model(), { tab: "mine" });
    expect(html).toContain("Sticky board");
    expect(html).toContain("Remove from My Yapps");
  });

  it("offers the catalog and the .xdc file on the Add tab", () => {
    const html = render(model(), { tab: "add" });
    expect(html).toContain("Browse the catalog");
    expect(html).toContain("An app file you already have");
    expect(html).toContain("or drop a .xdc file here");
    expect(html).toContain("Choose a .xdc file");
  });

  it("holds the list geometry with skeleton rows while My Yapps loads", () => {
    const html = render(model({ yapps: null }));
    expect(html).toContain('aria-busy="true"');
    expect(html).toContain('data-state="loading"');
    expect(html).toContain('data-part="skeleton-row"');
    expect(html).toContain("Checking the catalog");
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
    const html = render(model({ step: { kind: "privacy" } }), { tab: "add" });
    expect(html).toContain("Open the app catalog?");
    expect(html).toContain("yappers.io will see your IP address");
    expect(html).toContain("Open catalog");
  });

  it("shows the catalog list and one app's signed details", () => {
    const list = render(model({ step: { kind: "list", catalog: CATALOG } }), { tab: "add" });
    expect(list).toContain("App catalog");
    expect(list).toContain("Checklist");
    expect(list).toContain("A shared list");

    const details = render(model({ step: { kind: "details", catalog: CATALOG, app: CATALOG_APP } }), {
      addLabel: "Use this Yapp",
      tab: "add",
    });
    expect(details).toContain("Checksum");
    expect(details).toContain("a".repeat(64));
    expect(details).toContain("Use this Yapp");
  });

  it("says calmly that the catalog is not there yet, with no error notice, and keeps the built-in Yapps", () => {
    const unavailable = model({ catalogUnavailable: true });
    const add = render(unavailable, { tab: "add" });
    expect(add).toContain("The Yapp catalog isn&#x27;t available yet. The built-in Yapps are ready to use.");
    expect(add).not.toContain('role="alert"');
    expect(add).toContain("Browse the catalog");
    expect(render(unavailable)).toContain("Checklist");
    expect(render(model(), { tab: "add" })).not.toContain("isn&#x27;t available yet");
  });

  it("speaks Turkish", () => {
    const html = render(model({
      text: trCatalog.webxdc,
      catalogText: (value) => value.tr ?? value.en,
      bytes: (value) => formatBytes(value, "tr", trCatalog.common.units),
    }), { locale: "tr", tab: "add" });
    expect(html).toContain("Resmi");
    expect(html).toContain("Yapp&#x27;lerim");
    expect(html).toContain("Ekle");
    expect(html).toContain("Kataloğa göz at");
    expect(html).not.toContain("Browse the catalog");
  });
});

describe("YappPickerView Recent tab", () => {
  it("is not offered without an owner that offers it (Create channel, an app room)", () => {
    const html = render(model());
    expect(byRole(html, "tab", "Recent")).toBeNull();
    expect(html).not.toContain("webxdc-sessions");
  });

  it("sits between Official and My Yapps and reads nothing until it is shown", () => {
    const html = render(model(), { recent: RECENT });
    expect(byRole(html, "tab", "Recent")?.attrs["aria-selected"]).toBe("false");
    expect(html.indexOf(">Official<")).toBeLessThan(html.indexOf(">Recent<"));
    expect(html.indexOf(">Recent<")).toBeLessThan(html.indexOf(">My Yapps<"));
    expect(html).not.toContain("webxdc-sessions");
  });

  it("shows the composer history's own session list when chosen", () => {
    const html = render(model(), { recent: RECENT, tab: "recent" });
    expect(byRole(html, "tab", "Recent")?.attrs["aria-selected"]).toBe("true");
    expect(html).toContain('data-scope="webxdc-sessions"');
    expect(html).toContain("Loading your Yapps");
    expect(html).toContain('data-tab="recent"');
  });

  it("names the tab in every locale", () => {
    expect(render(model({ text: trCatalog.webxdc }), { recent: RECENT, locale: "tr" })).toContain("Son kullanılanlar");
  });
});
