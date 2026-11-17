import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { parseMarkup, textContent } from "../../test/markup";
import { EmojiGlyph, EmojiText } from "./EmojiGlyph";

const artwork = vi.hoisted(() => ({ drawing: true }));
vi.mock("../emoji/emojiGraphics", async (original) => ({
  ...(await original<typeof import("../emoji/emojiGraphics")>()),
  emojiGraphicUrl: (char: string) => artwork.drawing ? `/emoji/${[...char].map((point) =>
    point.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")).join("-")}.svg` : null,
}));
afterEach(() => { artwork.drawing = true; });

describe("local emoji glyph rendering", () => {
  it("retains the exact Unicode text under one local drawing image for selection and copying", () => {
    const unicode = "\u{1F469}\u{1F3FD}\u200d\u{1F680}";
    const html = renderToStaticMarkup(<EmojiGlyph char={unicode} />);
    expect(textContent(parseMarkup(html))).toBe(unicode);
    expect(html).toContain('data-state="ready"');
    expect(html).toContain("<img");
    expect(html).toContain('src="/emoji/1F469-1F3FD-200D-1F680.svg"');
    expect(html).not.toContain("<svg");
  });

  it("draws each repeated glyph as its own image with no shared inline ids", () => {
    const html = renderToStaticMarkup(<><EmojiGlyph char={"\u{1F3F4}"} /><EmojiGlyph char={"\u{1F3F4}"} /></>);
    expect((html.match(/<img/gu) ?? []).length).toBe(2);
    expect(html).not.toContain(" id=");
  });

  it("keeps the original readable Unicode when the collection has no drawing", () => {
    artwork.drawing = false;
    const html = renderToStaticMarkup(<EmojiGlyph char={"\u{1F602}"} />);
    expect(html).toContain('data-state="text"');
    expect(textContent(parseMarkup(html))).toBe("\u{1F602}");
    expect(html).not.toContain("<img");
  });

  it("segments complete ZWJ emoji without changing surrounding text or default text symbols", () => {
    const text = "hi \u{1F469}\u{1F3FD}\u200d\u{1F680} \u00a9 2026";
    const html = renderToStaticMarkup(<EmojiText text={text} />);
    expect(textContent(parseMarkup(html))).toBe(text);
    expect((html.match(/data-part="root"/gu) ?? []).length).toBe(1);
  });
});
