import { describe, expect, it } from "vitest";

import {
  MAX_ZOOM,
  MIN_ZOOM,
  centeredWindow,
  clampZoom,
  panWindow,
  windowSide,
  zoomOf,
  zoomWindow,
  type PhotoSize,
} from "./cropModel";

const LANDSCAPE: PhotoSize = { width: 1600, height: 1000 };
const PORTRAIT: PhotoSize = { width: 800, height: 1200 };
const SQUARE: PhotoSize = { width: 500, height: 500 };

describe("the crop window", () => {
  it("starts on the picture's whole short side, centred", () => {
    expect(centeredWindow(LANDSCAPE)).toEqual({ x: 300, y: 0, side: 1000 });
    expect(centeredWindow(PORTRAIT)).toEqual({ x: 0, y: 200, side: 800 });
    expect(centeredWindow(SQUARE)).toEqual({ x: 0, y: 0, side: 500 });
  });

  it("clamps the zoom to its range and reads a bad zoom as no zoom", () => {
    expect(clampZoom(0.2)).toBe(MIN_ZOOM);
    expect(clampZoom(99)).toBe(MAX_ZOOM);
    expect(clampZoom(2.5)).toBe(2.5);
    expect(clampZoom(Number.NaN)).toBe(MIN_ZOOM);
    expect(windowSide(LANDSCAPE, 2)).toBe(500);
  });

  it("zooms about the centre and reads the zoom back", () => {
    const zoomed = zoomWindow(LANDSCAPE, centeredWindow(LANDSCAPE), 2);
    expect(zoomed).toEqual({ x: 550, y: 250, side: 500 });
    expect(zoomOf(LANDSCAPE, zoomed)).toBe(2);
  });

  it("keeps the point under the pointer where it is while zooming", () => {
    const start = centeredWindow(LANDSCAPE);
    // The point at a quarter of the viewport in both directions.
    const before = { x: start.x + 0.25 * start.side, y: start.y + 0.25 * start.side };
    const zoomed = zoomWindow(LANDSCAPE, start, 2, 0.25, 0.25);
    expect(zoomed.x + 0.25 * zoomed.side).toBeCloseTo(before.x);
    expect(zoomed.y + 0.25 * zoomed.side).toBeCloseTo(before.y);
  });

  it("never lets a zoom leave the picture, at any anchor", () => {
    for (const [anchorX, anchorY] of [[0, 0], [1, 1], [0, 1], [1, 0]] as const) {
      const zoomed = zoomWindow(LANDSCAPE, centeredWindow(LANDSCAPE), 3, anchorX, anchorY);
      expect(zoomed.x).toBeGreaterThanOrEqual(0);
      expect(zoomed.y).toBeGreaterThanOrEqual(0);
      expect(zoomed.x + zoomed.side).toBeLessThanOrEqual(LANDSCAPE.width);
      expect(zoomed.y + zoomed.side).toBeLessThanOrEqual(LANDSCAPE.height);
    }
  });

  it("drags the picture with the pointer: the window moves the other way", () => {
    const zoomed = zoomWindow(LANDSCAPE, centeredWindow(LANDSCAPE), 2);
    // A 250 px viewport shows the 500 px window at 2 source pixels per pixel.
    const moved = panWindow(LANDSCAPE, zoomed, 50, -25, 250);
    expect(moved).toEqual({ x: 550 - 100, y: 250 + 50, side: 500 });
  });

  it("stops a drag at the picture's edge, and a short-side window cannot move across it", () => {
    const zoomed = zoomWindow(LANDSCAPE, centeredWindow(LANDSCAPE), 2);
    expect(panWindow(LANDSCAPE, zoomed, -100_000, 100_000, 250)).toEqual({ x: 1100, y: 0, side: 500 });
    expect(panWindow(LANDSCAPE, zoomed, 100_000, -100_000, 250)).toEqual({ x: 0, y: 500, side: 500 });
    // At zoom 1 the window spans the short side: only the long axis moves.
    const whole = panWindow(LANDSCAPE, centeredWindow(LANDSCAPE), 30, 30, 300);
    expect(whole.y).toBe(0);
    expect(whole.x).toBeCloseTo(300 - 100);
  });

  it("copes with a picture smaller than the viewport and one of no size", () => {
    const tiny: PhotoSize = { width: 40, height: 60 };
    expect(centeredWindow(tiny)).toEqual({ x: 0, y: 10, side: 40 });
    const empty: PhotoSize = { width: 0, height: 0 };
    const window = centeredWindow(empty);
    expect(Number.isFinite(window.x) && Number.isFinite(window.y) && window.side >= 1).toBe(true);
    expect(panWindow(empty, window, 5, 5, 0).side).toBe(window.side);
  });
});
