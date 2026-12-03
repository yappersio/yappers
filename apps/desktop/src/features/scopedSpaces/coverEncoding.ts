// Preparing a Space banner or a channel cover on this device before it is sent: the picture is
// cropped to a 4:1 band centred on the focal point the person chose, scaled down to at most
// 1600 x 400, and re-encoded as a JPEG through a canvas. The re-encode drops everything the
// original carried besides pixels (EXIF, GPS, thumbnails): the original bytes are never sent. What
// the webview itself writes beyond the backend's allow-list (WebKit's Exif and ICC segments) is
// dropped from the result (`stripRoomImageMetadata`).
// Quality then steps down until the file fits the limit. The sizing and the ladder are pure; the
// canvas side is `canvasCoverEncoder`, swapped for a fake in tests.

import type { PhotoSize } from "../../shared/ui/photo/cropModel";
import { stripRoomImageMetadata } from "../../shared/ui/photo/roomImageMetadata";

/** Width over height of every stored cover. */
export const COVER_ASPECT = 4;
/** The most bytes a stored cover may have (400 KB). */
export const COVER_MAX_BYTES = 409_600;
/** The output widths tried, largest first (a cover is at most 1600 x 400); a source narrower than the first is never enlarged. */
export const COVER_WIDTH_STEPS: readonly number[] = [1600, 1200, 800];
/** The JPEG qualities tried at each width, best first. */
export const COVER_QUALITY_STEPS: readonly number[] = [0.9, 0.82, 0.74, 0.66, 0.58, 0.5, 0.42, 0.34];

/** A focal point in percent of the picture's width and height, each 0 to 100. */
export interface CoverFocal {
  x: number;
  y: number;
}

export const CENTER_FOCAL: CoverFocal = { x: 50, y: 50 };

/** A window of the source picture, in source pixels. */
export interface CoverCrop {
  x: number;
  y: number;
  width: number;
  height: number;
}

export function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, Math.round(value)));
}

/**
 * The 4:1 window of a `size` picture centred on `focal`, moved back inside the picture where the
 * focal point is near an edge. It is the widest such window: a picture wider than 4:1 keeps its
 * full height, any other keeps its full width.
 */
export function coverCrop(size: PhotoSize, focal: CoverFocal): CoverCrop {
  const wide = size.width >= size.height * COVER_ASPECT;
  const width = wide ? size.height * COVER_ASPECT : size.width;
  const height = wide ? size.height : size.width / COVER_ASPECT;
  const x = Math.min(size.width - width, Math.max(0, (focal.x / 100) * size.width - width / 2));
  const y = Math.min(size.height - height, Math.max(0, (focal.y / 100) * size.height - height / 2));
  return { x, y, width, height };
}

/**
 * Where the point `focal` of the whole picture lies inside `crop`, in percent of the crop: the
 * focal point the stored (cropped) cover keeps, so a header of another shape still shows it.
 */
export function focalInCrop(size: PhotoSize, crop: CoverCrop, focal: CoverFocal): CoverFocal {
  const within = (point: number, whole: number, start: number, length: number) =>
    clampPercent((((point / 100) * whole - start) / length) * 100);
  return {
    x: within(focal.x, size.width, crop.x, crop.width),
    y: within(focal.y, size.height, crop.y, crop.height),
  };
}

/** The output widths to try for a crop `cropWidth` source pixels wide: the steps, the first capped at the crop. */
export function coverWidths(cropWidth: number): number[] {
  const source = Math.max(1, Math.floor(cropWidth));
  const largest = Math.min(COVER_WIDTH_STEPS[0], source);
  return [largest, ...COVER_WIDTH_STEPS.filter((width) => width < largest)];
}

/** The output height for `width`. */
export function coverHeight(width: number): number {
  return Math.max(1, Math.round(width / COVER_ASPECT));
}

/** Draws the crop at `width` x `height` and encodes it as a JPEG; `null` when the webview cannot. */
export interface CoverEncoder {
  encode(width: number, height: number, quality: number): Promise<Blob | null>;
}

export type CoverEncodeFailure = "unsupported" | "too_large" | "aborted";

export type CoverEncodeResult =
  | { kind: "encoded"; bytes: Uint8Array<ArrayBuffer>; width: number; height: number }
  | { kind: "failed"; reason: CoverEncodeFailure };

/**
 * The first (width, quality) whose JPEG fits `COVER_MAX_BYTES`: the best quality at the widest
 * size, then lower quality stepwise, then the next width down. A webview that answers another
 * type than JPEG cannot encode it, which is not the same as every file being too large.
 */
export async function encodeCover(
  encoder: CoverEncoder,
  cropWidth: number,
  signal?: AbortSignal,
): Promise<CoverEncodeResult> {
  let encodable = false;
  for (const width of coverWidths(cropWidth)) {
    const height = coverHeight(width);
    for (const quality of COVER_QUALITY_STEPS) {
      if (signal?.aborted === true) return { kind: "failed", reason: "aborted" };
      const blob = await encoder.encode(width, height, quality);
      if (blob === null || blob.type !== "image/jpeg") return { kind: "failed", reason: encodable ? "too_large" : "unsupported" };
      encodable = true;
      if (blob.size === 0) continue;
      const bytes = stripRoomImageMetadata(new Uint8Array(await blob.arrayBuffer()), "image/jpeg");
      if (bytes.byteLength <= COVER_MAX_BYTES) return { kind: "encoded", bytes, width, height };
    }
  }
  return { kind: "failed", reason: "too_large" };
}

/**
 * The encoder for `crop` of `bitmap`: each call draws a fresh canvas and asks the webview for a
 * JPEG. A JPEG has no alpha, so the canvas is filled white first.
 */
export function canvasCoverEncoder(bitmap: ImageBitmap, crop: CoverCrop): CoverEncoder {
  return {
    encode(width, height, quality) {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext("2d");
      if (context === null) return Promise.resolve(null);
      context.fillStyle = "#ffffff";
      context.fillRect(0, 0, width, height);
      context.imageSmoothingEnabled = true;
      context.imageSmoothingQuality = "high";
      context.drawImage(bitmap, crop.x, crop.y, crop.width, crop.height, 0, 0, width, height);
      return new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    },
  };
}

/** `bytes` as base64, for the command argument. */
export function coverBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.byteLength; offset += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  }
  return btoa(binary);
}
