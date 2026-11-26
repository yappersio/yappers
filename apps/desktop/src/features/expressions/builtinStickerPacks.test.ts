import { describe, expect, it } from "vitest";

import { BUILTIN_STICKER_PACKS, parseStickerPack } from "./builtinStickerPacks";
import { readStickerWebp, stickerWebpProblem } from "./stickerWebp";

const nodeFs: string = "node:fs";
const { readdirSync, readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readdirSync(path: URL): string[];
  readFileSync(path: URL, encoding?: "utf8"): Uint8Array & string;
};

const ROOT = new URL("../../assets/stickers/", import.meta.url);
const folders = readdirSync(ROOT).sort();

// Every bundled pack: a valid pack.json, every listed file present and within
// the sticker bounds, and no file the list leaves out. The host's own test
// (`every_bundled_sticker_is_canonical_and_stores_as_it_is`) decodes every
// frame of the same files.
describe("the bundled sticker packs", () => {
  it("exist, and every one loads", () => {
    expect(folders.length).toBeGreaterThan(0);
    expect(BUILTIN_STICKER_PACKS.map((pack) => pack.id)).toEqual(folders);
  });

  for (const folder of folders) {
    it(`${folder} has a valid pack.json and only valid stickers`, () => {
      const directory = new URL(`${folder}/`, ROOT);
      const pack = parseStickerPack(folder, JSON.parse(readFileSync(new URL("pack.json", directory), "utf8")));
      if (typeof pack === "string") throw new Error(`${folder}/pack.json: ${pack}`);
      const listed = pack.stickers.map((sticker) => sticker.file).sort();
      const present = readdirSync(directory).filter((name) => name !== "pack.json").sort();
      expect(present).toEqual(listed);
      for (const sticker of pack.stickers) {
        const bytes = Uint8Array.from(readFileSync(new URL(sticker.file, directory)));
        expect(stickerWebpProblem(bytes), `${folder}/${sticker.file}`).toBeNull();
      }
    });
  }
});

describe("the pack.json check", () => {
  const valid = {
    id: "demo",
    title: { en: "Demo", tr: "Demo", de: "Demo", es: "Demo", fr: "Démo", "pt-BR": "Demo" },
    author: "Someone",
    license: "CC0-1.0",
    stickers: [{ file: "wave.webp", title: "Wave", emoji: ["👋"] }],
  };

  it("accepts a complete pack", () => {
    expect(typeof parseStickerPack("demo", valid)).toBe("object");
  });

  it("refuses a missing language, a foreign folder, a bad file name and a duplicate", () => {
    expect(parseStickerPack("demo", { ...valid, title: { en: "Demo" } })).toBe("title has no tr");
    expect(parseStickerPack("other", valid)).toContain("is not its folder");
    expect(parseStickerPack("demo", { ...valid, stickers: [{ ...valid.stickers[0], file: "../x.webp" }] }))
      .toContain("not a .webp slug");
    expect(parseStickerPack("demo", { ...valid, stickers: [valid.stickers[0], valid.stickers[0]] }))
      .toContain("listed twice");
    expect(typeof parseStickerPack("demo", { ...valid, version: 1, futureField: 1 })).toBe("object");
    expect(parseStickerPack("demo", { ...valid, version: 2 })).toBe("needs a newer version");
    expect(parseStickerPack("demo", { ...valid, cover: "other.webp" })).toContain("cover");
  });
});

describe("the sticker WebP reader", () => {
  const placeholder = Uint8Array.from(
    readFileSync(new URL("yappers-test/bounce.webp", ROOT)),
  );

  it("reads the canvas, the frames and the loop of an animated sticker", () => {
    expect(readStickerWebp(placeholder)).toEqual({
      width: 128,
      height: 128,
      frames: 16,
      durationMs: 960,
      minFrameMs: 60,
      canonical: true,
    });
  });

  it("names metadata, trailing bytes and a cut file", () => {
    const trailing = new Uint8Array(placeholder.length + 4);
    trailing.set(placeholder);
    expect(stickerWebpProblem(trailing)).toBe("carries metadata or non-drawing chunks");
    expect(stickerWebpProblem(placeholder.slice(0, placeholder.length - 7))).toBe("not a WebP");
    expect(stickerWebpProblem(new Uint8Array([1, 2, 3]))).toBe("not a WebP");
  });
});
