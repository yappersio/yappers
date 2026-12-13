import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../bridge/scopedExpressionsBridge", () => ({
  expressionsDelete: vi.fn(() => Promise.resolve()),
  stickerPackPublish: vi.fn(() => Promise.resolve("e".repeat(64))),
  stickerPackUnpublish: vi.fn(() => Promise.resolve()),
  stickerPackForget: vi.fn(() => Promise.resolve()),
}));

import { expressionsDelete, stickerPackForget, stickerPackPublish, stickerPackUnpublish } from "../../bridge/scopedExpressionsBridge";
import { PUBLISH_DELAY_MS, moved, packStickers, parsePersonalStickerDocument, usePersonalStickers } from "./personalStickerStore";

const ID = "a".repeat(64);
const OTHER = "b".repeat(64);
const PACK = "c".repeat(32);
const EMPTY = { version: 1, packs: [], stickers: [], favourites: [] };

function sticker(id: string) {
  return { id, title: "", width: 64, height: 64, encodedBytes: 120 };
}

beforeEach(() => {
  usePersonalStickers.setState({ document: structuredClone(EMPTY) as never });
  vi.mocked(expressionsDelete).mockClear();
  vi.mocked(stickerPackPublish).mockClear();
  vi.mocked(stickerPackUnpublish).mockClear();
});

it("puts a received sticker in a private personal pack even when installs come first", () => {
  const store = usePersonalStickers.getState();
  store.upsertCatalogPack({ id: "cat", title: { en: "Catalog" }, version: "1", author: "A", license: "CC0", stickers: [] });
  store.createPack("Copy", { copiedFrom: OTHER });
  store.createPack("Shared", { public: true });
  store.add(sticker(ID));
  store.add(sticker(OTHER));
  const packs = usePersonalStickers.getState().document.packs;
  expect(packs.map(pack => pack.stickerIds)).toEqual([[], [], [], [ID, OTHER]]);
  expect(packs.at(-1)?.public).toBe(false);
});

describe("personal sticker document", () => {
  it("starts empty for a missing, unreadable, other-version or pack-less document", () => {
    expect(parsePersonalStickerDocument(null)).toEqual(EMPTY);
    expect(parsePersonalStickerDocument("{not json")).toEqual(EMPTY);
    expect(parsePersonalStickerDocument(JSON.stringify({ version: 2, stickers: [], packs: [] }))).toEqual(EMPTY);
    expect(parsePersonalStickerDocument(JSON.stringify({ version: 1, stickers: [] }))).toEqual(EMPTY);
  });

  it("keeps valid entries, drops malformed ones and pack entries that name no sticker", () => {
    const document = parsePersonalStickerDocument(
      JSON.stringify({
        version: 1,
        packs: [{ id: PACK, title: "Mine", public: false, stickerIds: [ID, OTHER] }, { id: "bad" }],
        stickers: [
          { id: ID, title: "wave", width: 64, height: 64, encodedBytes: 120, createdAtMs: 1, keywords: ["👋"] },
          { id: "not-hex", title: "bad" },
        ],
        favourites: [ID, 7],
      }),
    );
    expect(document.stickers.map((entry) => entry.id)).toEqual([ID]);
    expect(document.packs).toEqual([{ id: PACK, title: "Mine", public: false, stickerIds: [ID] }]);
    expect(document.favourites).toEqual([ID]);
  });
});

describe("personal packs", () => {
  it("puts a sticker in a default pack, then into the pack the person picks", () => {
    const store = usePersonalStickers.getState();
    store.add(sticker(ID));
    const [first] = usePersonalStickers.getState().document.packs;
    expect(first?.title).toBe("");
    expect(first?.stickerIds).toEqual([ID]);
    const cats = usePersonalStickers.getState().createPack("Cats");
    usePersonalStickers.getState().add({ ...sticker(OTHER), keywords: ["🐱"] }, cats);
    const document = usePersonalStickers.getState().document;
    const pack = document.packs.find((entry) => entry.id === cats);
    expect(pack && packStickers(document, pack).map((entry) => entry.keywords)).toEqual([["🐱"]]);
  });

  it("renames, reorders and publishes packs", () => {
    const store = usePersonalStickers.getState();
    const a = store.createPack("A");
    const b = usePersonalStickers.getState().createPack("B");
    usePersonalStickers.getState().movePack(b, -1);
    usePersonalStickers.getState().renamePack(a, "Alpha");
    usePersonalStickers.getState().setPackPublic(a, true);
    const packs = usePersonalStickers.getState().document.packs;
    expect(packs.map((pack) => pack.title)).toEqual(["B", "Alpha"]);
    expect(packs[1]?.public).toBe(true);
    expect(moved([{ id: "x" }, { id: "y" }], "x", -1).map((entry) => entry.id)).toEqual(["x", "y"]);
  });

  it("deletes a sticker's file only when no pack holds it any more", () => {
    const store = usePersonalStickers.getState();
    const a = store.createPack("A");
    const b = usePersonalStickers.getState().createPack("B");
    usePersonalStickers.getState().add(sticker(ID), a);
    usePersonalStickers.getState().add(sticker(ID), b);
    usePersonalStickers.getState().removeFromPack(a, ID);
    expect(expressionsDelete).not.toHaveBeenCalled();
    usePersonalStickers.getState().deletePack(b);
    expect(expressionsDelete).toHaveBeenCalledWith(ID);
    expect(usePersonalStickers.getState().document.stickers).toEqual([]);
  });
});

describe("a personal delete", () => {
  it("keeps a sticker an installed pack holds; only the personal entry goes", () => {
    usePersonalStickers.getState().add(sticker(ID));
    usePersonalStickers.getState().upsertCatalogPack({
      id: "dots", version: "1", title: { en: "Dots" }, author: "a", license: "CC0",
      stickers: [{ stickerId: ID, title: "", keywords: [], width: 64, height: 64, encodedBytes: 120 }],
    });
    const linked = usePersonalStickers.getState().createPack("Linked", { source: "https://example.test/p" });
    usePersonalStickers.getState().add(sticker(OTHER), linked);
    usePersonalStickers.getState().add(sticker(OTHER));

    usePersonalStickers.getState().remove(ID);
    usePersonalStickers.getState().remove(OTHER);
    expect(expressionsDelete).not.toHaveBeenCalled();
    const document = usePersonalStickers.getState().document;
    const own = document.packs.find((pack) => pack.catalog === undefined && pack.source === undefined);
    expect(own?.stickerIds).toEqual([]);
    expect(document.packs.find((pack) => pack.catalog !== undefined)?.stickerIds).toEqual([ID]);
    expect(document.packs.find((pack) => pack.id === linked)?.stickerIds).toEqual([OTHER]);
    expect(document.stickers.map((entry) => entry.id).sort()).toEqual([ID, OTHER]);
  });
});

describe("copied public packs", () => {
  it("stops serving a copied pack when it is deleted", () => {
    const pack = usePersonalStickers.getState().createPack("Dots", { copiedFrom: "c".repeat(64) });
    usePersonalStickers.getState().deletePack(pack);
    expect(stickerPackForget).toHaveBeenCalledWith("c".repeat(64));
  });
});

describe("public packs", () => {
  it("orders a privacy change after an in-flight publish", async () => {
    vi.useFakeTimers();
    try {
      let finish!: () => void;
      let visible = false;
      vi.mocked(stickerPackPublish).mockImplementationOnce(async () => {
        await new Promise<void>((resolve) => { finish = resolve; });
        visible = true;
        return "e".repeat(64);
      });
      vi.mocked(stickerPackUnpublish).mockImplementationOnce(async () => { visible = false; });
      const store = usePersonalStickers.getState();
      const pack = store.createPack("Delayed");
      store.add(sticker(ID), pack);
      store.setPackPublic(pack, true);
      await vi.advanceTimersByTimeAsync(PUBLISH_DELAY_MS);
      store.setPackPublic(pack, false);
      finish();
      await vi.advanceTimersByTimeAsync(0);
      expect(visible).toBe(false);
      expect(stickerPackUnpublish).toHaveBeenCalledOnce();
    } finally { vi.useRealTimers(); }
  });
  it("signs a public pack once its edits settle and unpublishes it when made private", async () => {
    vi.useFakeTimers();
    try {
      const pack = usePersonalStickers.getState().createPack("Cats");
      usePersonalStickers.getState().add({ ...sticker(ID), keywords: ["🐱"] }, pack);
      usePersonalStickers.getState().setPackPublic(pack, true);
      usePersonalStickers.getState().rename(ID, "P");
      usePersonalStickers.getState().rename(ID, "Paw");
      expect(stickerPackPublish).not.toHaveBeenCalled();
      vi.advanceTimersByTime(PUBLISH_DELAY_MS);
      expect(stickerPackPublish).toHaveBeenCalledTimes(1);
      expect(stickerPackPublish).toHaveBeenCalledWith(pack, "Cats", [{ stickerId: ID, title: "Paw", keywords: "🐱" }]);
      usePersonalStickers.getState().setPackPublic(pack, false);
      await vi.advanceTimersByTimeAsync(0);
      expect(stickerPackUnpublish).toHaveBeenCalledWith(pack);
    } finally {
      vi.useRealTimers();
    }
  });
});

// Review M10: a sticker's broadcast name is the person's own, empty until
// they give one, and editable after the import.
describe("personal sticker names", () => {
  it("renames a sticker, keeps its spaces and keeps the name inside the title bound", () => {
    usePersonalStickers.getState().add(sticker(ID));
    usePersonalStickers.getState().rename(ID, "wave hello");
    expect(usePersonalStickers.getState().document.stickers[0]?.title).toBe("wave hello");
    usePersonalStickers.getState().rename(ID, "é".repeat(40));
    expect(new TextEncoder().encode(
      usePersonalStickers.getState().document.stickers[0]?.title ?? "",
    ).length).toBeLessThanOrEqual(64);
  });
});
