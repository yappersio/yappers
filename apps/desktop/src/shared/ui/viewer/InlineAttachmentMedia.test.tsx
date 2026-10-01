import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart } from "../../../test/markup";
import { InlineAttachmentBody, type InlineAttachmentBodyProps } from "./InlineAttachmentMedia";

describe.each(["en", "tr"] as const)("InlineAttachmentBody (%s)", (locale) => {
  const source = { fileName: "track.ogg", mediaType: "audio/ogg", sizeBytes: 1_000,
    load: async () => new ArrayBuffer(1) };
  function render(props: Partial<InlineAttachmentBodyProps> = {}) {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <InlineAttachmentBody source={source} kind="audio" preview={null} failed={false} requested={false}
          onRequest={() => undefined} onFailed={() => undefined} onOpen={() => undefined} {...props}>
          <div data-scope="attachment-card" data-part="root">track.ogg</div>
        </InlineAttachmentBody>
      </I18nProvider>,
    );
  }
  it("offers manual Play before loading, keeps the card while loading, and never autoplays initial media", () => {
    expect(byRole(render(), "button", locale === "en" ? "Play" : "Oynat")).not.toBeNull();
    expect(hasPart(render({ requested: true }), "attachment-card", "root")).toBe(true);
    expect(render()).not.toContain("<audio");
    expect(render({ preview: { kind: "audio", url: "blob:audio" } })).toContain('preload="metadata"');
    expect(render({ preview: { kind: "audio", url: "blob:audio" } })).not.toContain("autoplay");
  });
  it("falls back to the file card after failed image or audio decode", () => {
    for (const kind of ["image", "audio"] as const) {
      const html = render({ kind, failed: true, preview: { kind, url: "blob:broken" } });
      expect(hasPart(html, "attachment-card", "root")).toBe(true);
      expect(hasPart(html, "inline-attachment", "image-open")).toBe(false);
      expect(hasPart(html, "viewer-player", "root")).toBe(false);
    }
  });
  it("opens a loaded inline picture through the existing viewer action", () => {
    const html = render({ kind: "image", preview: { kind: "image", url: "data:image/png;base64,safe" } });
    expect(hasPart(html, "inline-attachment", "image-open")).toBe(true);
    expect(hasPart(html, "attachment-card", "root")).toBe(true);
  });
});
