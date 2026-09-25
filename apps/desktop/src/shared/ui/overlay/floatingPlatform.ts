// The root-zoom-aware floating-ui platform (design-system 7.3, 8.8). Hub keeps
// 200 % root zoom (`document.documentElement.style.zoom`): the browser reports
// element rectangles in unzoomed pixels while fixed positions are resolved in
// zoomed CSS pixels, so the reference and the clipping rectangle are divided
// by the root zoom before floating-ui places anything.

import { platform, type Platform, type Rect } from "@floating-ui/react";

/** Parses a computed `zoom` value; anything unusable is 1. */
export function parseZoom(value: string | null | undefined): number {
  const zoom = Number.parseFloat(value ?? "");
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}

/** The root zoom of the document (1 without a DOM). */
export function readRootZoom(): number {
  if (typeof document === "undefined") return 1;
  return parseZoom(getComputedStyle(document.documentElement).zoom);
}

/** A rectangle in device-independent pixels, converted to zoomed CSS pixels. */
export function scaleRect(rect: Rect, zoom: number): Rect {
  if (zoom === 1) return rect;
  return {
    x: rect.x / zoom,
    y: rect.y / zoom,
    width: rect.width / zoom,
    height: rect.height / zoom,
  };
}

/** A viewport point (pointer coordinates) in zoomed CSS pixels. */
export function scalePoint(point: { x: number; y: number }, zoom: number): { x: number; y: number } {
  return zoom === 1 ? point : { x: point.x / zoom, y: point.y / zoom };
}

export const hubFloatingPlatform: Platform = {
  ...platform,
  async getElementRects(args) {
    const rects = await platform.getElementRects.call(this, args);
    return {
      reference: scaleRect(rects.reference, readRootZoom()),
      floating: rects.floating,
    };
  },
  async getClippingRect(args) {
    return scaleRect(await platform.getClippingRect.call(this, args), readRootZoom());
  },
};
