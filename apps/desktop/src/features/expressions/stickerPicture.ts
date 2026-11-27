// How a picked picture becomes sticker bytes in the WebView, before the
// host's import pipeline converts it (`hub_app::import_sticker`):
// - an animation (a GIF, an animated WebP) goes to the host as it is, which
//   converts it into an animated sticker within the bounds;
// - an SVG is drawn into a 320 px canvas from an <img> on a blob URL -- an
//   image never runs a script or loads an external reference -- and becomes
//   a PNG, which is then cropped like any still picture;
// - any other picture is cropped square in the crop dialog and sent as PNG,
//   which keeps its transparency.

import type { PhotoSpec } from "../../shared/ui/photo/photoEncoding";
import { readStickerWebp } from "./stickerWebp";

/** The picker's file types: `image/*` and SVG by name, for platforms that do not map it. */
export const STICKER_ACCEPT = "image/*,.svg";

/** The largest picked file read into the WebView. */
export const STICKER_PICK_MAX_BYTES = 32 * 1024 * 1024;

/** The edge an SVG is drawn at. */
export const SVG_RASTER_EDGE = 320;

/** What the crop dialog writes: a lossless PNG at most 320 px square. */
export const STICKER_CROP_SPEC: PhotoSpec = {
  formats: ["image/png"],
  maxBytes: STICKER_PICK_MAX_BYTES,
  sides: [320, 256, 192, 128],
  qualities: [1],
};

export type PictureKind = "animated" | "svg" | "still";

function startsWith(bytes: Uint8Array, text: string): boolean {
  return text.split("").every((character, index) => bytes[index] === character.charCodeAt(0));
}

/** Whether a picked file is an animation, an SVG or a still picture, from its first bytes. */
export function pictureKind(name: string, type: string, bytes: Uint8Array): PictureKind {
  if (startsWith(bytes, "GIF8")) return "animated";
  if (startsWith(bytes, "RIFF") && (readStickerWebp(bytes)?.frames ?? 1) > 1) return "animated";
  // Animated WebP whose container this reader cannot vouch for still goes to
  // the host, whose decoder decides.
  if (startsWith(bytes, "RIFF") && bytes.length > 20 && String.fromCharCode(...bytes.slice(12, 16)) === "VP8X"
    && (bytes[20] & 0x02) !== 0) {
    return "animated";
  }
  const head = new TextDecoder().decode(bytes.slice(0, 512)).trimStart().toLowerCase();
  if (type === "image/svg+xml" || name.toLowerCase().endsWith(".svg") || head.startsWith("<svg")
    || (head.startsWith("<?xml") && head.includes("<svg"))) {
    return "svg";
  }
  return "still";
}

/** The size an SVG of `width` x `height` is drawn at inside the raster edge, keeping its shape. */
export function svgRasterSize(width: number, height: number): { width: number; height: number } {
  const w = width > 0 ? width : SVG_RASTER_EDGE;
  const h = height > 0 ? height : SVG_RASTER_EDGE;
  const scale = SVG_RASTER_EDGE / Math.max(w, h);
  return { width: Math.max(1, Math.round(w * scale)), height: Math.max(1, Math.round(h * scale)) };
}

/**
 * Draws an SVG as a transparent PNG at most 320 px on its long side. The SVG
 * is only ever an image: loaded from a blob URL into an <img>, it runs no
 * script and fetches no external reference.
 */
export async function rasterizeSvg(bytes: Uint8Array): Promise<File> {
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  const url = URL.createObjectURL(new Blob([copy], { type: "image/svg+xml" }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    const size = svgRasterSize(image.naturalWidth, image.naturalHeight);
    const canvas = document.createElement("canvas");
    canvas.width = size.width;
    canvas.height = size.height;
    const context = canvas.getContext("2d");
    if (context === null) throw Object.assign(new Error("sticker_invalid"), { code: "sticker_invalid" });
    context.drawImage(image, 0, 0, size.width, size.height);
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
    if (blob === null) throw Object.assign(new Error("sticker_invalid"), { code: "sticker_invalid" });
    return new File([blob], "sticker.png", { type: "image/png" });
  } finally {
    URL.revokeObjectURL(url);
  }
}
