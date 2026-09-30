// The square crop of a picked photo (test round 1, T9). The crop is a window over the picture: a
// square of `side` source pixels with its top-left at (`x`, `y`), which the reader drags and
// zooms; what the window covers is what is kept. Pure: sizes in, windows out, all in source
// pixels, so the rules (a window never leaves the picture, a zoom keeps the point under the
// pointer) are tested without a canvas.

export interface PhotoSize {
  width: number;
  height: number;
}

/** The part of the picture the crop keeps. */
export interface CropWindow {
  x: number;
  y: number;
  side: number;
}

/** Zoom 1 keeps the picture's whole short side. */
export const MIN_ZOOM = 1;
export const MAX_ZOOM = 4;
/** The keyboard's zoom step. */
export const ZOOM_STEP = 0.25;

export function clampZoom(zoom: number): number {
  if (!Number.isFinite(zoom)) return MIN_ZOOM;
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/** The window side at `zoom`: the picture's short side divided by the zoom. */
export function windowSide(size: PhotoSize, zoom: number): number {
  return Math.max(1, Math.min(size.width, size.height)) / clampZoom(zoom);
}

/** A window of `side` with its top-left at (`x`, `y`), moved to lie inside the picture. */
function place(size: PhotoSize, side: number, x: number, y: number): CropWindow {
  return {
    x: clamp(x, 0, Math.max(0, size.width - side)),
    y: clamp(y, 0, Math.max(0, size.height - side)),
    side,
  };
}

/** The window at `zoom` centred on the picture; the whole short side by default. */
export function centeredWindow(size: PhotoSize, zoom: number = MIN_ZOOM): CropWindow {
  const side = windowSide(size, zoom);
  return place(size, side, (size.width - side) / 2, (size.height - side) / 2);
}

/** The zoom `crop` stands at. */
export function zoomOf(size: PhotoSize, crop: CropWindow): number {
  return clampZoom(Math.max(1, Math.min(size.width, size.height)) / crop.side);
}

/**
 * Drags the picture by (`dx`, `dy`) pixels of a `viewport`-pixel square: the picture follows the
 * pointer, so the window moves the other way.
 */
export function panWindow(
  size: PhotoSize,
  crop: CropWindow,
  dx: number,
  dy: number,
  viewport: number,
): CropWindow {
  const scale = crop.side / Math.max(1, viewport);
  return place(size, crop.side, crop.x - dx * scale, crop.y - dy * scale);
}

/**
 * Changes the zoom and keeps the picture point under (`anchorX`, `anchorY`) -- fractions of the
 * viewport, the centre by default -- where it is, as far as the picture's edges allow.
 */
export function zoomWindow(
  size: PhotoSize,
  crop: CropWindow,
  zoom: number,
  anchorX: number = 0.5,
  anchorY: number = 0.5,
): CropWindow {
  const side = windowSide(size, zoom);
  const pointX = crop.x + anchorX * crop.side;
  const pointY = crop.y + anchorY * crop.side;
  return place(size, side, pointX - anchorX * side, pointY - anchorY * side);
}
