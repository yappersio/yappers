import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedCoverSummary } from "../../bridge/scopedCoverBridge";
import { coversMessages } from "../../i18n/catalogs/en/covers";
import { I18nProvider } from "../../i18n/I18nProvider";
import { IDLE_SNAPSHOT, type ImageSnapshot } from "../../shared/ui/photo/imageLoader";
import { byRole, hasPart } from "../../test/markup";

import { ScopedCoverEditor } from "./ScopedCoverEditor";

const cover: ScopedCoverSummary = {
  operationId: "a".repeat(64), mediaType: "image/jpeg", pixelWidth: 1600, pixelHeight: 400,
  encodedBytes: 90_000, focalX: 25, focalY: 75, available: true,
};

function editor(kind: "banner" | "cover", summary: ScopedCoverSummary | null, image: ImageSnapshot = IDLE_SNAPSHOT): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedCoverEditor kind={kind} cover={summary} image={image} toastKey="k"
        onSave={async () => ({ ok: true })} onClear={async () => ({ ok: true })} />
    </I18nProvider>,
  );
}

describe("ScopedCoverEditor", () => {
  it("offers Choose image and no Remove or picker while nothing is set", () => {
    const html = editor("banner", null);
    expect(html).toContain(coversMessages.choose);
    expect(html).not.toContain(coversMessages.replace);
    expect(byRole(html, "button", coversMessages.remove)).toBeNull();
    expect(byRole(html, "slider")).toBeNull();
  });

  it("states the size bound for a banner and for a cover", () => {
    expect(editor("banner", null)).toContain("1600 x 400 px, 400 KB");
    expect(editor("cover", null)).toContain("1600 x 400 px, 400 KB");
    expect(editor("banner", null)).toContain(coversMessages.bannerHint);
    expect(editor("cover", null)).toContain("Shown behind the channel");
  });

  it("shows the stored picture's focal point and offers Replace and Remove", () => {
    const html = editor("cover", cover, { status: "ready", url: "blob:stored" });
    expect(html).toContain(coversMessages.replace);
    expect(byRole(html, "button", coversMessages.remove)).not.toBeNull();
    const slider = byRole(html, "slider", coversMessages.focalLabel);
    expect(slider?.attrs["aria-valuetext"]).toBe(coversMessages.focalValue(25, 75));
    expect(html).toContain("left:25%;top:75%");
    // Nothing is changed yet: no Save, no Cancel.
    expect(html).not.toContain(`>${coversMessages.save}<`);
    expect(html).not.toContain(`>${coversMessages.cancel}<`);
  });

  it("says it is fetching while the stored picture is not on this device yet, and when that failed", () => {
    expect(editor("banner", cover, { status: "loading", url: null })).toContain(coversMessages.loading);
    expect(editor("banner", cover, { status: "failed", url: null })).toContain(coversMessages.failed);
    expect(hasPart(editor("banner", cover, { status: "loading", url: null }), "cover-picker", "frame")).toBe(false);
  });
});

describe("the cover catalog", () => {
  it("names the kind in every state line", () => {
    expect(coversMessages.saved(true)).not.toBe(coversMessages.saved(false));
    expect(coversMessages.removeTitle(true)).not.toBe(coversMessages.removeTitle(false));
    expect(coversMessages.encodeError("too_large")).toContain("400 KB");
  });
});
