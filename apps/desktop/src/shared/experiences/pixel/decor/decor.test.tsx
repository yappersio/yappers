// Markup tests of Pixel City's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by text, accessible names and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../../i18n/I18nProvider";
import { hasPart, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { PixelGrid } from "../art/pixelArt";
import { paintPixelGrid } from "./PixelSprite";
import { Texture } from "./Texture";
import { Wordmark } from "./Wordmark";

type Locale = "en" | "tr";

function html(element: ReactElement, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {element}
    </I18nProvider>,
  );
}

function render(element: ReactElement, locale: Locale = "en"): MarkupNode {
  return parseMarkup(html(element, locale));
}


describe("Pixel City's small decor", () => {
  it("names the product where the wordmark is not a link", () => {
    expect(textContent(render(<Wordmark size="md" />))).toContain("Yappers");
  });

  it("draws only the dither texture", () => {
    expect(hasPart(html(<Texture kind="dither" />), "texture", "root")).toBe(true);
    expect(hasPart(html(<Texture kind="scanlines" />), "texture", "root")).toBe(false);
  });
});

describe("Pixel City's canvas", () => {
  /** A canvas stand-in (no DOM here) that records its bitmap size and every paint. */
  function fakeCanvas() {
    const putImageData = vi.fn();
    const canvas = { width: 300, height: 150, getContext: () => ({ putImageData }) };
    return { canvas, putImageData, element: canvas as unknown as HTMLCanvasElement };
  }

  it("paints nothing, and keeps its bitmap, for a grid whose box is not measured yet", () => {
    const { canvas, putImageData, element } = fakeCanvas();
    const ImageDataSpy = vi.fn();
    vi.stubGlobal("ImageData", ImageDataSpy);
    try {
      expect(paintPixelGrid(element, new PixelGrid(0, 12))).toBe(false);
      expect(paintPixelGrid(element, new PixelGrid(40, 0))).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
    expect(ImageDataSpy).not.toHaveBeenCalled();
    expect(putImageData).not.toHaveBeenCalled();
    expect([canvas.width, canvas.height]).toEqual([300, 150]);
  });

  it("sizes the bitmap to the grid and paints it once the size is known", () => {
    const { canvas, putImageData, element } = fakeCanvas();
    vi.stubGlobal(
      "ImageData",
      class {
        constructor(
          readonly data: Uint8ClampedArray,
          readonly width: number,
          readonly height: number,
        ) {}
      },
    );
    try {
      expect(paintPixelGrid(element, new PixelGrid(4, 3))).toBe(true);
    } finally {
      vi.unstubAllGlobals();
    }
    expect([canvas.width, canvas.height]).toEqual([4, 3]);
    expect(putImageData).toHaveBeenCalledTimes(1);
  });
});
