import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart } from "../../../test/markup";
import { imageFrame, InlineAttachmentBody, type InlineAttachmentBodyProps } from "./InlineAttachmentMedia";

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
