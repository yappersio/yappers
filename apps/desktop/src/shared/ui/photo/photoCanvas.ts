// The canvas side of the photo crop (test round 1, T9): drawing the crop window into the preview
// and into the encoder's output. Everything that needs a DOM lives here so the rest of the crop
// (`cropModel.ts`, `photoEncoding.ts`, `photoSource.ts`) runs, and is tested, without one.

import type { CropWindow } from "./cropModel";
import type { PhotoEncoder, PhotoMediaType } from "./photoEncoding";

/**
 * Draws `crop` of `bitmap` over the whole of `canvas`, smoothed. A bitmap that was closed meanwhile
 * (its dialog closed a frame ago; a closed bitmap is 0 by 0) leaves the last picture on the canvas.
 */
export function drawCrop(canvas: HTMLCanvasElement, bitmap: ImageBitmap, crop: CropWindow): void {
  const context = canvas.getContext("2d");
  if (context === null || bitmap.width === 0) return;
  context.imageSmoothingEnabled = true;
  context.imageSmoothingQuality = "high";
  context.clearRect(0, 0, canvas.width, canvas.height);
  context.drawImage(bitmap, crop.x, crop.y, crop.side, crop.side, 0, 0, canvas.width, canvas.height);
}

/**
 * The encoder for `crop` of `bitmap`: each call draws a fresh square canvas of the asked side and
 * asks the webview to encode it. A JPEG has no alpha, so it is drawn over white; a webview that
 * cannot encode `type` answers a PNG, which the ladder reads as "not supported".
 */
export function canvasPhotoEncoder(bitmap: ImageBitmap, crop: CropWindow): PhotoEncoder {
  return {
    encode(side: number, type: PhotoMediaType, quality: number): Promise<Blob | null> {
      const canvas = document.createElement("canvas");
      canvas.width = side;
      canvas.height = side;
      const context = canvas.getContext("2d");
      if (context === null) return Promise.resolve(null);
      if (type === "image/jpeg") {
        context.fillStyle = "#ffffff";
        context.fillRect(0, 0, side, side);
      }
      context.imageSmoothingEnabled = true;
      context.imageSmoothingQuality = "high";
      context.drawImage(bitmap, crop.x, crop.y, crop.side, crop.side, 0, 0, side, side);
      return new Promise((resolve) => canvas.toBlob(resolve, type, quality));
    },
  };
}

const ALPHA_PROBE_SIDE = 32;

/** Whether the crop of `bitmap` has a see-through pixel: a logo on a clear ground, say. */
export function cropHasTransparency(bitmap: ImageBitmap, crop: CropWindow): boolean {
  const canvas = document.createElement("canvas");
  canvas.width = ALPHA_PROBE_SIDE;
  canvas.height = ALPHA_PROBE_SIDE;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (context === null) return false;
  context.drawImage(bitmap, crop.x, crop.y, crop.side, crop.side, 0, 0, ALPHA_PROBE_SIDE, ALPHA_PROBE_SIDE);
  const { data } = context.getImageData(0, 0, ALPHA_PROBE_SIDE, ALPHA_PROBE_SIDE);
  for (let index = 3; index < data.length; index += 4) {
    if (data[index] < 250) return true;
  }
  return false;
}
