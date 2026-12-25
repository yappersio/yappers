import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { StickerImage } from "./StickerImage";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const css = readFileSync(new URL("./expressions.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");

describe("an animated sticker's box", () => {
  // The first render is the off-screen one: no image, so nothing inside gives the box a width.
  it("carries the picture's own width while it is paused", () => {
    const html = renderToStaticMarkup(
      <StickerImage alt="Hi" source={{ url: "blob:x", animationMs: 900, width: 320, height: 160 }} />,
    );
    expect(html).toContain('data-state="paused"');
    expect(html).not.toContain("<img");
    expect(html).toContain("--hub-sticker-ratio:320 / 160");
    expect(html).toContain("--hub-sticker-width:320px");
  });

  it("takes its size in a message from the picture, never from its content", () => {
    const start = css.indexOf("\n.hub-scope-sticker-message.hub-part-root .hub-sticker-image {");
    expect(start).toBeGreaterThanOrEqual(0);
    const box = css.slice(start, css.indexOf("}", start));
    expect(box).toMatch(/inline-size:\s*min\(160px, var\(--hub-sticker-width, 160px\)/);
    expect(box).toMatch(/aspect-ratio:\s*var\(--hub-sticker-ratio/);
  });
});
