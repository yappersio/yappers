import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

const stored: Uint8Array[] = [];
vi.mock("../../bridge/scopedExpressionsBridge", () => ({
  expressionsDelete: vi.fn(() => Promise.resolve()),
  expressionsStickerBytes: vi.fn(),
  expressionsStoreSticker: vi.fn((bytes: Uint8Array) => {
    stored.push(bytes);
    if (bytes[0] === 0xee) return Promise.reject(Object.assign(new Error("bad"), { code: "sticker_invalid" }));
    return Promise.resolve({ stickerId: String(stored.length).padStart(64, "0"), title: "", width: 320, height: 320, encodedBytes: bytes.length });
  }),
  stickerPackPublish: vi.fn(() => Promise.resolve("e".repeat(64))),
  stickerPackUnpublish: vi.fn(() => Promise.resolve()),
  stickerPackForget: vi.fn(() => Promise.resolve()),
}));

import { I18nProvider } from "../../i18n/I18nProvider";
import { appReadsManifest, LIMITS, sniff } from "../../shared/stickerPack/core.mjs";
import { MakePackDialog } from "./MakePackDialog";
import {
  exportMadePack,
  movedDraft,
  packInput,
  prepareSticker,
  saveMadePack,
  saveProblems,
  type PackDraftSticker,
} from "./makePack";
import { packStickers, usePersonalStickers } from "./personalStickerStore";

const gif = (frames: number) => Uint8Array.from([
  ..."GIF89a".split("").map((c) => c.charCodeAt(0)), 0, 0, 0, 0, 0, 0, 0,
  ...Array.from({ length: frames }, () => [0x00, 0x2c, 1, 2, 3]).flat(),
]);
const apng = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, 0, 0, 0, 0, ..."acTL".split("").map((c) => c.charCodeAt(0)), 0, 0, 0, 0]);
const u16be = (value: number) => [value >> 8 & 0xff, value & 0xff];
const u16le = (value: number) => [value & 0xff, value >> 8 & 0xff];
const u32be = (value: number) => [value >>> 24 & 0xff, value >>> 16 & 0xff, value >>> 8 & 0xff, value & 0xff];
const pngHeader = (width: number, height: number) => Uint8Array.from([
  0x89, ..."PNG".split("").map((c) => c.charCodeAt(0)), 13, 10, 26, 10,
  0, 0, 0, 13, ..."IHDR".split("").map((c) => c.charCodeAt(0)), ...u32be(width), ...u32be(height), 8, 6, 0, 0, 0,
]);
const jpegHeader = (width: number, height: number) => Uint8Array.from([
  0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, ...u16be(height), ...u16be(width), 3, ...Array(9).fill(0),
]);
const gifHeader = (width: number, height: number) => Uint8Array.from([
  ..."GIF89a".split("").map((c) => c.charCodeAt(0)), ...u16le(width), ...u16le(height), 0, 0, 0,
]);
const webpHeader = (width: number, height: number) => {
  const w = width - 1;
  const h = height - 1;
  return Uint8Array.from([
    ..."RIFF".split("").map((c) => c.charCodeAt(0)), 22, 0, 0, 0,
    ..."WEBP".split("").map((c) => c.charCodeAt(0)), ..."VP8X".split("").map((c) => c.charCodeAt(0)), 10, 0, 0, 0,
    0, 0, 0, 0, w & 0xff, w >> 8 & 0xff, w >> 16 & 0xff, h & 0xff, h >> 8 & 0xff, h >> 16 & 0xff,
  ]);
};
const file = (name: string, bytes: Uint8Array, type = "", size = bytes.length) => ({
  name, type, size, arrayBuffer: () => Promise.resolve(bytes.slice().buffer),
});
const draft = (key: string, title = "", emoji = "", first = 1): PackDraftSticker => ({
  key, bytes: Uint8Array.from([first, 2, 3]), extension: "png", animated: false, base: key, title, emoji,
});

function render(node: React.ReactNode, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>);
}

beforeEach(() => {
  stored.length = 0;
  usePersonalStickers.setState({ document: { version: 1, packs: [], stickers: [], favourites: [] } });
});

describe("picking pictures for a pack", () => {
  it("keeps animations as they are and refuses what the host would refuse", async () => {
    const kept = await prepareSticker(file("dance.gif", gif(3)), 0);
    expect(kept).toMatchObject({ extension: "gif", animated: true, base: "dance" });
    expect(await prepareSticker(file("spin.png", apng), 0)).toEqual({ refused: "apng", name: "spin.png" });
    expect(await prepareSticker(file("notes.txt", new TextEncoder().encode("hello")), 0)).toEqual({ refused: "type", name: "notes.txt" });
    expect(await prepareSticker(file("x.gif", gif(3)), 120)).toEqual({ refused: "full", name: "x.gif" });
    const big = new Uint8Array(2 * 1024 * 1024 + 1);
    big.set(gif(3));
    expect(await prepareSticker(file("big.gif", big), 0)).toEqual({ refused: "too_large", name: "big.gif" });
  });

  it("reads the size each image header declares", () => {
    expect(sniff(pngHeader(30_000, 20_000))).toMatchObject({ kind: "png", width: 30_000, height: 20_000 });
    expect(sniff(jpegHeader(640, 480))).toMatchObject({ kind: "jpeg", width: 640, height: 480 });
    // Every start-of-frame marker declares the size: lossless (C3), arithmetic (C9) and the
    // hierarchical ones, not only baseline and progressive; DHT (C4) and DAC (CC) do not.
    for (const marker of [0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf]) {
      const header = jpegHeader(9000, 300);
      header[3] = marker;
      expect(sniff(header), marker.toString(16)).toMatchObject({ kind: "jpeg", width: 9000, height: 300 });
    }
    const huffman = Uint8Array.from([0xff, 0xd8, 0xff, 0xc4, 0, 7, 0, 0x12, 0x34, 0x56, 0x78, ...jpegHeader(640, 480).slice(2)]);
    expect(sniff(huffman)).toMatchObject({ kind: "jpeg", width: 640, height: 480 });
    expect(sniff(gifHeader(96, 64))).toMatchObject({ kind: "gif", width: 96, height: 64 });
    expect(sniff(webpHeader(4000, 3000))).toMatchObject({ kind: "webp", width: 4000, height: 3000 });
  });

  it("refuses an oversized file before reading it, and a huge declared canvas before decoding it", async () => {
    const unread = vi.fn(() => Promise.resolve(new ArrayBuffer(0)));
    expect(await prepareSticker({ name: "huge.png", type: "image/png", size: LIMITS.imageBytes + 1, arrayBuffer: unread }, 0))
      .toEqual({ refused: "too_large", name: "huge.png" });
    expect(unread).not.toHaveBeenCalled();

    const bomb = pngHeader(30_000, 30_000);
    expect(bomb.length).toBeLessThan(1024);
    expect(await prepareSticker(file("bomb.png", bomb), 0)).toEqual({ refused: "too_large", name: "bomb.png" });
    expect(await prepareSticker(file("dense.png", pngHeader(5000, 5000)), 0)).toEqual({ refused: "too_large", name: "dense.png" });
  });

  it("reorders drafts and names their files from titles", () => {
    const drafts = [draft("a", "Wave"), draft("b"), draft("c", "Wave")];
    expect(movedDraft(drafts, "b", -1).map((entry) => entry.key)).toEqual(["b", "a", "c"]);
    expect(movedDraft(drafts, "a", -1).map((entry) => entry.key)).toEqual(["a", "b", "c"]);
    const input = packInput("Party", "Ann", "MIT", "c", drafts);
    expect(input.stickers.map((sticker) => sticker.file)).toEqual(["wave.png", "b.png", "wave-2.png"]);
    expect(input.cover).toBe("wave-2.png");
  });

  it("needs a name and a picture to save", () => {
    expect(saveProblems("", []).map((problem) => problem.field)).toEqual(["title", "stickers"]);
    expect(saveProblems("Party", [draft("a")])).toEqual([]);
  });
});

describe("saving a made pack into my stickers", () => {
  it("stores every picture through the host and keeps one pack, cover first, with titles and emoji", async () => {
    const progress: number[] = [];
    const result = await saveMadePack("Party", "b", [draft("a", "Wave", "👋"), draft("b", "Cat", "🐱 😺", 2)], (done) => progress.push(done), new AbortController().signal);
    expect(result).toBe("added");
    expect(progress).toEqual([1, 2]);
    const document = usePersonalStickers.getState().document;
    expect(document.packs).toHaveLength(1);
    expect(document.packs[0]?.title).toBe("Party");
    expect(packStickers(document, document.packs[0]!).map((sticker) => [sticker.title, sticker.keywords])).toEqual([
      ["Cat", ["🐱", "😺"]],
      ["Wave", ["👋"]],
    ]);
  });

  it("keeps nothing when a picture fails", async () => {
    await expect(saveMadePack("Party", "a", [draft("a"), draft("b", "", "", 0xee)], () => {}, new AbortController().signal)).rejects.toThrow();
    expect(usePersonalStickers.getState().document.packs).toEqual([]);
  });

  it("stops when cancelled", async () => {
    const controller = new AbortController();
    controller.abort();
    expect(await saveMadePack("Party", "a", [draft("a")], () => {}, controller.signal)).toBe("cancelled");
    expect(usePersonalStickers.getState().document.packs).toEqual([]);
  });
});

describe("exporting a made pack", () => {
  it("writes the zip the app reads back from a link, with an author", () => {
    const missing = exportMadePack("Party", "", "MIT", "a", [draft("a")]);
    expect(missing.zip).toBeNull();
    expect(missing.problems.map((problem) => problem.field)).toContain("author");
    const result = exportMadePack("Party", "Ann", "CC0-1.0", "b", [draft("a", "Wave", "👋"), draft("b", "Cat")]);
    expect(result.problems).toEqual([]);
    expect(result.manifest).toMatchObject({ id: "party", cover: "cat.png", author: "Ann", license: "CC0-1.0" });
    expect(appReadsManifest(JSON.stringify(result.manifest))).toBeNull();
    expect(result.zip?.subarray(0, 4)).toEqual(Uint8Array.from([0x50, 0x4b, 0x03, 0x04]));
  });
});

describe("the make a pack dialog", () => {
  it("shows the name, the picker, each picture's fields and Save pack", () => {
    const html = render(<MakePackDialog open portal={false} onClose={() => {}} initial={{ name: "Party", drafts: [draft("a", "Wave"), draft("b")] }} />);
    expect(html).toContain("Make a sticker pack");
    expect(html).toContain("Add pictures");
    expect(html).toContain("2 of 120");
    expect(html).toContain('value="Wave"');
    expect(html).toContain("Save pack");
    expect(html).toContain("Move up");
    expect(html).toContain("Cover");
  });

  it("speaks Turkish", () => {
    const html = render(<MakePackDialog open portal={false} onClose={() => {}} />, "tr");
    expect(html).toContain("Çıkartma paketi oluştur");
    expect(html).toContain("Henüz resim yok.");
    expect(html).toContain("Paketi kaydet");
  });
});
