import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { DM_STICKER_REFUSALS } from "../messages/DmStickerView";
import { StickerFigure } from "./StickerFigure";
import { STICKER_BYTES_START, stickerBytesStep, type StickerBytesState } from "./useStickerBytes";

function figure(state: StickerBytesState): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <StickerFigure view={state.view} title="Wave" fallback={<p data-file-card="">wave.webp</p>} />
    </I18nProvider>,
  );
}

describe("a received sticker's read", () => {
  it("shows the loading tile while the host fetches it, then the sticker once its bytes arrive", () => {
    expect(figure(STICKER_BYTES_START)).toContain('data-part="loading"');
    const shown = stickerBytesStep(STICKER_BYTES_START, {
      kind: "loaded",
      source: { url: "blob:sticker", animationMs: null, width: 96, height: 96, bytes: new Uint8Array() },
    });
    const html = figure(shown);
    expect(html).toContain('src="blob:sticker"');
    expect(html).toContain('alt="Wave"');
    expect(html).not.toContain("data-file-card");
    // A tap opens the sticker's info sheet.
    expect(html).toContain('aria-haspopup="dialog"');
  });

  it("holds an animated sticker in a box of its own size until it is on screen", () => {
    const shown = stickerBytesStep(STICKER_BYTES_START, {
      kind: "loaded",
      source: { url: "blob:dance", animationMs: 960, width: 128, height: 64, bytes: new Uint8Array() },
    });
    const html = figure(shown);
    expect(html).toContain('data-state="paused"');
    expect(html).toContain("--hub-sticker-ratio:128 / 64");
    expect(html).toContain('aria-label="Wave"');
    expect(html).not.toContain('src="blob:dance"');
  });

  it("falls back to the file card for good when the bytes do not match the sticker", () => {
    expect(DM_STICKER_REFUSALS.has("dm_attachment_corrupt")).toBe(true);
    expect(DM_STICKER_REFUSALS.has("dm_attachment_preview_too_large")).toBe(true);
    const refused = stickerBytesStep(STICKER_BYTES_START, { kind: "failed", refused: true, held: false });
    expect(figure(refused)).toContain("data-file-card");
    // The file arriving later changes nothing: no fetch makes the bytes match.
    expect(stickerBytesStep(refused, { kind: "held" })).toBe(refused);
  });

  it("shows the file card after a failed fetch and reads again once the file arrives", () => {
    expect(DM_STICKER_REFUSALS.has("dm_attachment_sender_unreachable")).toBe(false);
    const failed = stickerBytesStep(STICKER_BYTES_START, { kind: "failed", refused: false, held: false });
    expect(figure(failed)).toContain("data-file-card");
    const retried = stickerBytesStep(failed, { kind: "held" });
    expect(retried).toEqual({ view: { kind: "loading" }, attempt: 1, retryWhenHeld: false });
    // One more read only: a second arrival does not start a third.
    expect(stickerBytesStep(retried, { kind: "held" })).toBe(retried);
  });

  it("does not loop on a failure while the file is already here", () => {
    const failed = stickerBytesStep(STICKER_BYTES_START, { kind: "failed", refused: false, held: true });
    expect(stickerBytesStep(failed, { kind: "held" })).toBe(failed);
  });
});
