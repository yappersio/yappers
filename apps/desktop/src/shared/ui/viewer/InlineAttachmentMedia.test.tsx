import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart } from "../../../test/markup";
import { HubAttachmentCard } from "../composite/HubAttachmentCard";
import { imageFrame, InlineAttachmentBody, type InlineAttachmentBodyProps } from "./InlineAttachmentMedia";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");

describe.each(["en", "tr"] as const)("InlineAttachmentBody (%s)", (locale) => {
  const source = { fileName: "clip.webm", mediaType: "video/webm", sizeBytes: 1_000,
    load: async () => new ArrayBuffer(1) };
  function render(props: Partial<InlineAttachmentBodyProps> = {}) {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <InlineAttachmentBody source={source} kind="video" preview={null} requested={false} playable
          onPlay={() => undefined} onFailed={() => undefined} onOpen={() => undefined}
          band={<div data-scope="attachment-card" data-part="root">clip.webm</div>} {...props} />
      </I18nProvider>,
    );
  }
  it("offers manual Play on a video before loading, keeps the band, and never autoplays initial media", () => {
    expect(byRole(render(), "button", locale === "en" ? "Play" : "Oynat")).not.toBeNull();
    expect(hasPart(render({ requested: true }), "attachment-card", "root")).toBe(true);
    expect(render()).not.toContain("<video");
    expect(render({ preview: { kind: "video", url: "blob:video" } })).toContain("<video");
    expect(render({ preview: { kind: "video", url: "blob:video" } })).not.toContain("autoplay");
  });
  it("draws a local video's first frame and its length behind Play, and keeps Play", () => {
    const html = render({ poster: { url: "data:image/jpeg;base64,safe", width: 640, height: 360, duration: 75 } });
    expect(hasPart(html, "inline-attachment", "poster")).toBe(true);
    expect(html).not.toContain("<img");
    expect(render({ playable: false })).toContain("<svg");
    expect(html).toContain("1:15");
    expect(byRole(html, "button", locale === "en" ? "Play" : "Oynat")).not.toBeNull();
    expect(hasPart(render(), "inline-attachment", "poster")).toBe(false);
  });
  // Decision 2026-12-14: a video with no poster is one centred Play over the well, never a file glyph
  // beside it; the glyph stands alone only while nothing can play.
  it("marks a video without a poster with one centred Play, or the glyph alone when it cannot play", () => {
    const html = render();
    expect(hasPart(html, "inline-attachment", "play")).toBe(true);
    expect(hasPart(html, "inline-attachment", "glyph")).toBe(false);
    expect(html).not.toContain("lucide-file");
    const waiting = render({ playable: false });
    expect(hasPart(waiting, "inline-attachment", "play")).toBe(false);
    expect(hasPart(waiting, "inline-attachment", "glyph")).toBe(true);
    expect(hasPart(waiting, "inline-attachment", "arriving")).toBe(true);
  });
  it("keeps the picture's box and band while it loads, and opens a loaded picture through the viewer action", () => {
    const loading = render({ kind: "image" });
    expect(hasPart(loading, "inline-attachment", "placeholder")).toBe(true);
    expect(hasPart(loading, "inline-attachment", "band")).toBe(true);
    const html = render({ kind: "image", preview: { kind: "image", url: "data:image/png;base64,safe" } });
    expect(hasPart(html, "inline-attachment", "image-open")).toBe(true);
    expect(hasPart(html, "attachment-card", "root")).toBe(true);
  });
});

// test 0.0.1 #118: a small picture showed as a thin strip in a large black box.
describe("imageFrame", () => {
  it("keeps a picture smaller than a thumbnail at its natural size, never upscaled", () => {
    expect(imageFrame({ width: 200, height: 150 })).toEqual({
      image: { width: 200, height: 150 }, frame: { width: 200, height: 150 }, bandBelow: false });
  });
  it("fits a scaled-down picture inside 360 px with its ratio kept, a narrow one over its band", () => {
    expect(imageFrame({ width: 256, height: 192 }).frame).toEqual({ width: 360, height: 270 });
    expect(imageFrame({ width: 85, height: 256 })).toEqual({
      image: { width: 120, height: 360 }, frame: { width: 176, height: 360 }, bandBelow: true });
  });
  it("caps a wide strip without an empty box, and puts the band of a short picture under it", () => {
    expect(imageFrame({ width: 256, height: 13 })).toEqual({
      image: { width: 360, height: 18 }, frame: { width: 360, height: 18 }, bandBelow: true });
    expect(imageFrame({ width: 24, height: 24 })).toEqual({
      image: { width: 24, height: 24 }, frame: { width: 176, height: 24 }, bandBelow: true });
  });
});

// Decision 2026-12-04: a video or picture still arriving is one clean tile -- the well, and the
// file's card as the tile's own footer with one caption line, the cancel at that line's end and
// the download as a slim bar on the tile's bottom edge; no Play floats over it while it arrives.
describe("a picture or video still arriving", () => {
  const source = { fileName: "trailer.mp4", mediaType: "video/mp4", sizeBytes: 23_383_244,
    load: async () => new ArrayBuffer(1) };
  const meta = "22.3 MB · 14% · 259.9 KB/s";
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <InlineAttachmentBody source={source} kind="video" preview={null} requested={false} playable
        onPlay={() => undefined} onFailed={() => undefined} onOpen={() => undefined}
        band={<HubAttachmentCard variant="band" name="trailer.mp4" mediaType="video/mp4" meta={meta}
          state="transferring" progress={0.14}
          action={<button type="button" aria-label="Cancel download">x</button>} />} />
    </I18nProvider>,
  );

  it("keeps the card inside the tile, with one caption line, its action and a progress bar", () => {
    const body = html.indexOf('data-part="body"');
    const band = html.indexOf('data-part="band"');
    expect(body).toBeGreaterThan(-1);
    expect(band).toBeGreaterThan(body);
    expect(html.match(/data-part="meta"/g)).toHaveLength(1);
    expect(html).toContain(meta);
    expect(html).toContain('data-state="transferring"');
    expect(html).toContain('data-part="progress"');
    expect(html).toContain('data-part="action"');
    expect(byRole(html, "button", "Cancel download")).not.toBeNull();
    expect(html).not.toContain("data-ready");
  });

  it("styles the arriving tile's card as its flush footer, the bar on its edge and one centred spinner", () => {
    const css = readFileSync(new URL("../../../styles/features/attachment-viewer.css", import.meta.url), "utf8");
    const notReady = ".hub-scope-inline-attachment.hub-part-body:not([data-ready]) > .hub-part-band";
    expect(css).toContain(`${notReady} {
  /* Inside the well's own edge`);
    expect(css).toContain("inset: auto var(--hub-line-width, 0px) var(--hub-line-width, 0px);");
    expect(css).toContain(`${notReady}
  .hub-scope-attachment-card.hub-part-progress {`);
    // While it arrives the centred mark becomes a spinner in place of Play or the glyph, never beside them.
    expect(css).toMatch(/:has\(\.hub-scope-attachment-card\.hub-part-root\[data-state="transferring"\]\)\s*> \.hub-part-play \.lucide-play \{\s*display: none;/);
    expect(css).toMatch(/:has\(\.hub-scope-attachment-card\.hub-part-root\[data-state="transferring"\]\)\s*> \.hub-part-glyph > svg \{\s*display: none;/);
    expect(css).toMatch(/:has\(\.hub-scope-attachment-card\.hub-part-root\[data-state="transferring"\]\)\s*> \.hub-part-glyph > \.hub-part-arriving \{\s*display: grid;/);
  });
});
