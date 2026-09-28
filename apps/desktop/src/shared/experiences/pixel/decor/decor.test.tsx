// Markup tests of Pixel City's decor (design-system 6.6): rendered with
// renderToStaticMarkup in en and tr, asserted by text, accessible names and
// anatomy hooks.

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../../i18n/I18nProvider";
import { byRole, countRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { PixelGrid } from "../art/pixelArt";
import { ChannelStart } from "./ChannelStart";
import { paintPixelGrid } from "./PixelSprite";
import { SpaceHeader } from "./SpaceHeader";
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

function part(root: MarkupNode, scope: string, name: string): MarkupNode | null {
  const visit = (node: MarkupNode): MarkupNode | null => {
    if (node.attrs["data-scope"] === scope && node.attrs["data-part"] === name) return node;
    for (const child of node.children) {
      const found = visit(child);
      if (found !== null) return found;
    }
    return null;
  };
  return visit(root);
}

const TOKYO = { id: "space-tokyo", name: "Tokyo Crew", code: "TCR" };
const ARTWORK = { kind: "artwork", id: "tokyo" } as const;

describe("Pixel City's place header", () => {
  it("draws the name on its plate and states E2E, with the full phrase for assistive technology", () => {
    for (const locale of ["en", "tr"] as const) {
      const root = render(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" />, locale);
      expect(textContent(part(root, "space-header", "name") ?? root)).toBe("Tokyo Crew");
      const e2ee = part(root, "space-header", "e2ee");
      expect(e2ee).not.toBeNull();
      expect(textContent(e2ee ?? root)).toContain("E2E");
      expect(textContent(e2ee ?? root)).toContain(locale === "en" ? "End-to-end encrypted" : "U\u00e7tan uca \u015fifreli");
    }
  });

  it("states only the facts the app reports", () => {
    const bare = render(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" />);
    expect(textContent(part(bare, "space-header", "meta") ?? bare)).not.toMatch(/here now|member/);
    const facts = { syncing: null, members: 48, online: 6, peers: null };
    const full = render(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" facts={facts} />);
    const meta = textContent(part(full, "space-header", "meta") ?? full);
    expect(meta).toContain("6 here now");
    expect(meta).toContain("48 members");
  });

  it("shows the refresh sign only while it is true, with Retry after a failure", () => {
    expect(part(render(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" />), "space-header", "sign")).toBeNull();
    const failed = html(<SpaceHeader space={TOKYO} place={ARTWORK} status="error" onRetry={() => undefined} />);
    expect(hasPart(failed, "space-header", "sign")).toBe(true);
    expect(byRole(failed, "button", "Retry")).not.toBeNull();
  });

  it("makes the plate the Space menu only when the screen gives one", () => {
    expect(countRole(html(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" />), "button")).toBe(0);
    const menu = { label: "Tokyo Crew menu", items: [{ id: "invite", label: "Invite", onSelect: () => undefined }] };
    const withMenu = html(<SpaceHeader space={TOKYO} place={ARTWORK} status="ready" menu={menu} />);
    expect(byRole(withMenu, "button", "Tokyo Crew menu")).not.toBeNull();
  });
});

describe("Pixel City's channel start", () => {
  // THEME2: the start is the place's landmark sprite only; the welcome and the encryption note
  // are the channel view's own lines in every look (features/scopedSpaces/ScopedChannelStart).
  it("draws the place's landmark as a decorative mark, with no words of its own", () => {
    const root = render(<ChannelStart channel={{ id: "general", name: "general" }} space={TOKYO} place={ARTWORK} />);
    const start = part(root, "channel-start", "root");
    expect(start?.attrs["aria-hidden"]).toBe("true");
    expect(textContent(root)).toBe("");
  });
});

describe("Pixel City's small decor", () => {
  it("names the product where the wordmark is not a link", () => {
    expect(textContent(render(<Wordmark size="md" />))).toContain("Hub");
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
