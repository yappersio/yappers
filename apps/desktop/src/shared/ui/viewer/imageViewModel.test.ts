import { describe, expect, it } from "vitest";

import {
  MAX_SCALE,
  clampView,
  fitScale,
  fittedView,
  isFitted,
  panBy,
  wheelFactor,
  zoomAt,
  zoomPercent,
} from "./imageViewModel";

const STAGE = { width: 800, height: 600 };

describe("fitScale", () => {
  it("shrinks a large picture to fit and never enlarges a small one", () => {
    expect(fitScale(STAGE, { width: 1600, height: 600 })).toBe(0.5);
    expect(fitScale(STAGE, { width: 800, height: 1200 })).toBe(0.5);
    expect(fitScale(STAGE, { width: 200, height: 100 })).toBe(1);
  });

  it("is 1 while a size is not known yet", () => {
    expect(fitScale({ width: 0, height: 0 }, { width: 100, height: 100 })).toBe(1);
    expect(fitScale(STAGE, { width: 0, height: 0 })).toBe(1);
  });
});

describe("fittedView", () => {
  it("centres the whole picture", () => {
    expect(fittedView(STAGE, { width: 1600, height: 600 })).toEqual({ scale: 0.5, x: 0, y: 150 });
    expect(fittedView(STAGE, { width: 200, height: 100 })).toEqual({ scale: 1, x: 300, y: 250 });
  });
});

describe("clampView", () => {
  const image = { width: 2000, height: 1000 };

  it("centres an axis the picture does not fill and holds the edges of one it overfills", () => {
    expect(clampView({ scale: 0.1, x: 999, y: 999 }, STAGE, image)).toEqual({ scale: 0.1, x: 300, y: 250 });
    expect(clampView({ scale: 1, x: 50, y: 50 }, STAGE, image)).toEqual({ scale: 1, x: 0, y: 0 });
    expect(clampView({ scale: 1, x: -5000, y: -5000 }, STAGE, image)).toEqual({ scale: 1, x: -1200, y: -400 });
    expect(clampView({ scale: 1, x: -300, y: -100 }, STAGE, image)).toEqual({ scale: 1, x: -300, y: -100 });
  });
});

describe("zoomAt", () => {
  const image = { width: 2000, height: 1000 };
  const fit = fittedView(STAGE, image);

  it("keeps the picture point under the pointer where it was", () => {
    const anchor = { x: 500, y: 300 };
    const before = { x: (anchor.x - fit.x) / fit.scale, y: (anchor.y - fit.y) / fit.scale };
    const zoomed = zoomAt(fit, 1, anchor, STAGE, image);
    expect(zoomed.scale).toBe(1);
    expect((anchor.x - zoomed.x) / zoomed.scale).toBeCloseTo(before.x, 6);
    expect((anchor.y - zoomed.y) / zoomed.scale).toBeCloseTo(before.y, 6);
  });

  it("never zooms out past the fit or in past the maximum", () => {
    expect(zoomAt(fit, 0.01, { x: 0, y: 0 }, STAGE, image)).toEqual(fit);
    expect(zoomAt(fit, 1000, { x: 400, y: 300 }, STAGE, image).scale).toBe(MAX_SCALE);
  });

  it("returns to the fit view when it zooms back out", () => {
    const zoomed = zoomAt(fit, 1, { x: 700, y: 500 }, STAGE, image);
    expect(zoomAt(zoomed, fit.scale, { x: 700, y: 500 }, STAGE, image)).toEqual(fit);
  });
});

describe("panBy", () => {
  const image = { width: 2000, height: 1000 };

  it("moves a zoomed picture and stops at its edges", () => {
    const view = { scale: 1, x: -100, y: -100 };
    expect(panBy(view, { x: -50, y: 20 }, STAGE, image)).toEqual({ scale: 1, x: -150, y: -80 });
    expect(panBy(view, { x: 500, y: 500 }, STAGE, image)).toEqual({ scale: 1, x: 0, y: 0 });
    expect(panBy(view, { x: -5000, y: -5000 }, STAGE, image)).toEqual({ scale: 1, x: -1200, y: -400 });
  });

  it("does not move a picture that fits", () => {
    const fit = fittedView(STAGE, image);
    expect(panBy(fit, { x: 40, y: 40 }, STAGE, image)).toEqual(fit);
  });
});

describe("wheelFactor", () => {
  const notch = { deltaMode: 0, ctrlKey: false };

  it("zooms in on a wheel up and out on a wheel down, by the same amount both ways", () => {
    const up = wheelFactor({ ...notch, deltaY: -100 }, 600);
    const down = wheelFactor({ ...notch, deltaY: 100 }, 600);
    expect(up).toBeGreaterThan(1);
    expect(down).toBeLessThan(1);
    expect(up * down).toBeCloseTo(1, 10);
  });

  it("reads lines and pages in pixels, and a pinch more sharply", () => {
    expect(wheelFactor({ deltaMode: 1, ctrlKey: false, deltaY: -3 }, 600)).toBeCloseTo(
      wheelFactor({ ...notch, deltaY: -48 }, 600),
      10,
    );
    expect(wheelFactor({ deltaMode: 2, ctrlKey: false, deltaY: -1 }, 600)).toBeCloseTo(
      wheelFactor({ ...notch, deltaY: -600 }, 600),
      10,
    );
    expect(wheelFactor({ deltaMode: 0, ctrlKey: true, deltaY: -5 }, 600)).toBeGreaterThan(
      wheelFactor({ ...notch, deltaY: -5 }, 600),
    );
  });
});

describe("isFitted and zoomPercent", () => {
  it("knows the fit view and rounds the zoom to whole percent", () => {
    const image = { width: 2000, height: 1000 };
    expect(isFitted(fittedView(STAGE, image), STAGE, image)).toBe(true);
    expect(isFitted({ scale: 1, x: 0, y: 0 }, STAGE, image)).toBe(false);
    expect(zoomPercent(0.4)).toBe(40);
    expect(zoomPercent(1.234)).toBe(123);
  });
});
