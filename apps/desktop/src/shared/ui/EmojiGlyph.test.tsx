import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { parseMarkup, textContent } from "../../test/markup";
import { EmojiGlyph, EmojiText, namespaceEmojiSvg } from "./EmojiGlyph";

const artwork = vi.hoisted(() => ({ phase: "ready" as "loading" | "ready" | "failed",
  body: '<defs><clipPath id="clip"><path d="M0 0h36v36H0z"/></clipPath></defs><g clip-path="url(#clip)"><path fill="#ffcc4d" d="M0 0h36v36H0z"/></g>' }));
vi.mock("../emoji/emojiGraphics", async (original) => ({
  ...(await original<typeof import("../emoji/emojiGraphics")>()),
  useEmojiGraphic: () => ({ phase: artwork.phase,
    graphic: artwork.phase === "ready" ? { body: artwork.body, width: 36, height: 36 } : null }),
}));
afterEach(() => { artwork.phase = "ready"; });

describe("local emoji glyph rendering", () => {
  it("retains the exact Unicode text under local artwork for selection and copying", () => {
    const unicode = "\u{1F469}\u{1F3FD}\u200d\u{1F680}";
    const html = renderToStaticMarkup(<EmojiGlyph char={unicode} />);
    expect(textContent(parseMarkup(html))).toBe(unicode);
    expect(html).toContain('data-state="ready"');
    expect(html).toContain("<svg");
    expect(html).not.toContain("http");
  });

  it("namespaces repeated inline drawing ids and their references independently", () => {
    const html = renderToStaticMarkup(<><EmojiGlyph char={"\u{1F3F4}"} /><EmojiGlyph char={"\u{1F3F4}"} /></>);
    const ids = [...html.matchAll(/id="([^"]+-clip)"/gu)].map((match) => match[1]);
    expect(ids).toHaveLength(2);
    expect(new Set(ids).size).toBe(2);
    for (const id of ids) expect(html).toContain(`url(#${id})`);
    expect(namespaceEmojiSvg('<path id="p"/><use href="#p"/><use xlink:href="#p"/>', "one"))
      .toBe('<path id="one-p"/><use href="#one-p"/><use xlink:href="#one-p"/>');
  });

  it("keeps the original readable Unicode when the graphics asset fails", () => {
    artwork.phase = "failed";
    const html = renderToStaticMarkup(<EmojiGlyph char={"\u{1F602}"} />);
    expect(html).toContain('data-state="failed"');
    expect(textContent(parseMarkup(html))).toBe("\u{1F602}");
    expect(html).not.toContain("<svg");
  });

  it("segments complete ZWJ emoji without changing surrounding text or default text symbols", () => {
    const text = "hi \u{1F469}\u{1F3FD}\u200d\u{1F680} \u00a9 2026";
    const html = renderToStaticMarkup(<EmojiText text={text} />);
    expect(textContent(parseMarkup(html))).toBe(text);
    expect((html.match(/data-part="root"/gu) ?? []).length).toBe(1);
  });
});
