import { describe, expect, it } from "vitest";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL): Uint8Array;
};

import { pictureKind, svgRasterSize } from "./stickerPicture";

const ascii = (text: string) => new TextEncoder().encode(text);

describe("a picked picture's path", () => {
  it("sends animations as they are, rasterises SVG and crops the rest", () => {
    const animated = Uint8Array.from(readFileSync(new URL("../../assets/stickers/yappers-test/bounce.webp", import.meta.url)));
    expect(pictureKind("bounce.webp", "image/webp", animated)).toBe("animated");
    expect(pictureKind("a.gif", "image/gif", ascii("GIF89a....."))).toBe("animated");
    expect(pictureKind("logo.svg", "", ascii("<svg xmlns='http://www.w3.org/2000/svg'/>"))).toBe("svg");
    expect(pictureKind("x", "", ascii("<?xml version='1.0'?>\n<svg/>"))).toBe("svg");
    expect(pictureKind("photo.png", "image/png", ascii("\x89PNG\r\n\x1a\n"))).toBe("still");
  });

  it("draws an SVG at most 320 px on its long side, keeping its shape", () => {
    expect(svgRasterSize(100, 50)).toEqual({ width: 320, height: 160 });
    expect(svgRasterSize(1000, 2000)).toEqual({ width: 160, height: 320 });
    expect(svgRasterSize(0, 0)).toEqual({ width: 320, height: 320 });
  });
});
