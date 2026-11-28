import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../bridge/scopedExpressionsBridge", () => ({
  expressionsDelete: vi.fn(() => Promise.resolve()),
  stickerPackForget: vi.fn(() => Promise.resolve()),
  stickerPackPublish: vi.fn(() => Promise.resolve("e".repeat(64))),
  stickerPackUnpublish: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../bridge/stickerCatalogBridge", () => ({
  stickerCatalogFetch: vi.fn(),
  stickerCatalogCover: vi.fn(),
  stickerCatalogInstall: vi.fn(),
}));

import { expressionsDelete } from "../../bridge/scopedExpressionsBridge";
import type { StickerCatalog } from "../../bridge/stickerCatalogBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { AddStickerDialog } from "./AddStickerDialog";
import { usePersonalStickers, type CatalogPackInstall, type PersonalPack } from "./personalStickerStore";
import { installCatalogPack, StickerCatalogList } from "./StickerCatalogDialog";
import {
  autoUpdateDue,
  parseStickerCatalogPreferences,
  useStickerCatalogSettings,
} from "./stickerCatalogSettings";
import {
  runStickerCatalogAutoUpdate,
  type CatalogUpdateDeps,
} from "./stickerCatalogUpdates";

const EMPTY = { version: 1, packs: [], stickers: [], favourites: [] } as const;
const STICKER_A = "a".repeat(64);
const STICKER_B = "b".repeat(64);

function render(node: React.ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>,
  );
}

function catalog(): StickerCatalog {
  return {
    catalogSha256: "c".repeat(64),
    keyFingerprint: "d".repeat(64),
    packs: [
      {
        id: "example",
        version: "1.0.0",
        title: { en: "Dots", tr: "Noktalar" },
        author: "Yappers",
        license: "CC0-1.0",
        cover: "one.webp",
        stickerCount: 2,
        totalSize: 300,
      },
      {
        id: "older",
        version: "2.0.0",
        title: { en: "Older pack" },
        author: "Ada",
        license: "MIT",
        cover: "two.webp",
        stickerCount: 1,
        totalSize: 100,
      },
    ],
  };
}

function installPack(version: string, stickers: string[]): CatalogPackInstall {
  return {
    id: "older",
    version,
    title: { en: "Older pack" },
    author: "Ada",
    license: "MIT",
    stickers: stickers.map((stickerId, index) => ({
      stickerId,
      title: `Sticker ${index}`,
      keywords: ["👋"],
      width: 96,
      height: 96,
      encodedBytes: 200,
    })),
  };
}

function installedPack(): PersonalPack {
  return {
    id: "1".repeat(32),
    title: "Older pack",
    public: false,
    stickerIds: [STICKER_A],
    catalog: {
      id: "older",
      version: "1.0.0",
      title: { en: "Older pack" },
      author: "Ada",
      license: "MIT",
    },
  };
}

beforeEach(() => {
  usePersonalStickers.setState({ document: structuredClone(EMPTY) as never });
  useStickerCatalogSettings.setState({
    preferences: { version: 1, autoUpdate: false, lastCheckedAt: null },
  });
  vi.mocked(expressionsDelete).mockClear();
});

describe("the sticker catalog list", () => {
  it("shows each pack's title, author, license, size and its Add, Update or Remove action", () => {
    const html = render(
      <StickerCatalogList
        catalog={catalog()}
        packs={[installedPack()]}
        busy={null}
        onAdd={() => {}}
        onUpdate={() => {}}
        onRemove={() => {}}
      />,
    );
    expect(html).toContain("Dots");
    expect(html).toContain("Yappers · CC0-1.0");
    expect(html).toContain("2 stickers");
    expect(html).toContain("Add");
    expect(html).toContain("Older pack");
    expect(html).toContain("Version 2.0.0 is available");
    expect(html).toContain("Update");
    expect(html).toContain("Remove: Older pack");
    expect(html).not.toContain("Remove: Dots");
  });

  it("says so when the catalog is empty", () => {
    const html = render(
      <StickerCatalogList
        catalog={{ ...catalog(), packs: [] }}
        packs={[]}
        busy={null}
        onAdd={() => {}}
        onUpdate={() => {}}
        onRemove={() => {}}
      />,
    );
    expect(html).toContain("No packs are available right now.");
  });
});

describe("downloaded catalog packs", () => {
  it("adds a pack as a catalog pack and updates it in place", () => {
    const id = usePersonalStickers.getState().upsertCatalogPack(installPack("1.0.0", [STICKER_A]));
    let document = usePersonalStickers.getState().document;
    let pack = document.packs.find((entry) => entry.id === id);
    expect(pack?.catalog).toMatchObject({ id: "older", version: "1.0.0", author: "Ada", license: "MIT" });
    expect(pack?.stickerIds).toEqual([STICKER_A]);
    expect(document.stickers.find((sticker) => sticker.id === STICKER_A)?.keywords).toEqual(["👋"]);

    const sameId = usePersonalStickers.getState().upsertCatalogPack(installPack("2.0.0", [STICKER_B]));
    document = usePersonalStickers.getState().document;
    pack = document.packs.find((entry) => entry.id === sameId);
    expect(sameId).toBe(id);
    expect(pack?.catalog?.version).toBe("2.0.0");
    expect(pack?.stickerIds).toEqual([STICKER_B]);
    expect(document.stickers.map((sticker) => sticker.id)).toEqual([STICKER_B]);
    expect(expressionsDelete).toHaveBeenCalledWith(STICKER_A);
  });

  it("adds no pack when the host's install fails", async () => {
    const upsert = vi.fn();
    await expect(
      installCatalogPack("example", {
        install: () => Promise.reject({ code: "sticker_catalog_storage" }),
        upsert,
      }),
    ).rejects.toEqual({ code: "sticker_catalog_storage" });
    expect(upsert).not.toHaveBeenCalled();
    expect(usePersonalStickers.getState().document.packs).toEqual([]);
  });

  it("removes the pack and its files without touching anything else", () => {
    const id = usePersonalStickers.getState().upsertCatalogPack(installPack("1.0.0", [STICKER_A]));
    usePersonalStickers.getState().deletePack(id);
    const document = usePersonalStickers.getState().document;
    expect(document.packs).toEqual([]);
    expect(document.stickers).toEqual([]);
    expect(expressionsDelete).toHaveBeenCalledWith(STICKER_A);
  });
});

describe("automatic updates", () => {
  it("are off by default and never due until the person turns them on", () => {
    const preferences = parseStickerCatalogPreferences(null);
    expect(preferences.autoUpdate).toBe(false);
    expect(autoUpdateDue(preferences, Date.now())).toBe(false);
    expect(autoUpdateDue({ ...preferences, autoUpdate: true }, 1_000)).toBe(true);
    expect(
      autoUpdateDue(
        { version: 1, autoUpdate: true, lastCheckedAt: 1_000 },
        1_000 + 60_000,
      ),
    ).toBe(false);
    expect(
      autoUpdateDue(
        { version: 1, autoUpdate: true, lastCheckedAt: 1_000 },
        1_000 + 24 * 60 * 60 * 1000,
      ),
    ).toBe(true);
  });

  it("skips the fetch when no installed pack came from the catalog", async () => {
    useStickerCatalogSettings.setState({
      preferences: { version: 1, autoUpdate: true, lastCheckedAt: null },
    });
    const fetchCatalog = vi.fn(() => Promise.resolve(catalog()));
    const deps: CatalogUpdateDeps = {
      fetchCatalog,
      install: () => Promise.resolve(installPack("2.0.0", [STICKER_B])),
      installed: () => [{
        id: "2".repeat(32),
        title: "Mine",
        public: false,
        stickerIds: [],
      }],
      upsert: vi.fn(),
      now: () => 5_000,
    };
    expect(await runStickerCatalogAutoUpdate(deps)).toEqual([]);
    expect(fetchCatalog).not.toHaveBeenCalled();
  });

  it("does not fetch while the switch is off, and updates only newer installed packs once on", async () => {
    const fetchCatalog = vi.fn(() => Promise.resolve(catalog()));
    const upsert = vi.fn();
    const deps: CatalogUpdateDeps = {
      fetchCatalog,
      install: (id) => Promise.resolve(installPack("2.0.0", [STICKER_B])),
      installed: () => [installedPack()],
      upsert,
      now: () => 5_000,
    };
    expect(await runStickerCatalogAutoUpdate(deps)).toEqual([]);
    expect(fetchCatalog).not.toHaveBeenCalled();

    useStickerCatalogSettings.setState({
      preferences: { version: 1, autoUpdate: true, lastCheckedAt: null },
    });
    expect(await runStickerCatalogAutoUpdate(deps)).toEqual(["older"]);
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
    expect(upsert).toHaveBeenCalledTimes(1);
    expect(useStickerCatalogSettings.getState().preferences.lastCheckedAt).toBe(5_000);

    // The same day is not checked again.
    expect(await runStickerCatalogAutoUpdate(deps)).toEqual([]);
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
  });
});

describe("the sticker picker", () => {
  it("offers Browse packs from the add dialog when the catalog is available", () => {
    const html = render(<AddStickerDialog open onClose={() => {}} onBrowsePacks={() => {}} portal={false} />);
    expect(html).toContain("Browse packs");
    expect(render(<AddStickerDialog open onClose={() => {}} portal={false} />)).not.toContain("Browse packs");
  });
});
