import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../../i18n/catalogs/en";
import { I18nProvider } from "../../../i18n/I18nProvider";
import type { Locale } from "../../../i18n/types";
import { byRole, hasPart } from "../../../test/markup";

import { ViewerBody, viewerFileInfo, viewerNote, type ViewerBodyProps } from "./AttachmentViewer";
import type { PreviewContent, ViewerSource } from "./previewContent";
import type { PreviewState } from "./useAttachmentPreview";

const UNITS = enCatalog.common.units;

function sourceOf(fileName: string, mediaType: string, sizeBytes = 2_000): ViewerSource {
  return { fileName, mediaType, sizeBytes, load: vi.fn() };
}

function body(
  fileName: string,
  mediaType: string,
  state: PreviewState,
  overrides: Partial<ViewerBodyProps> = {},
  locale: Locale = "en",
): string {
  const source = sourceOf(fileName, mediaType);
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ViewerBody
        source={source}
        info={viewerFileInfo(source, state)}
        state={state}
        undecodable={false}
        filled={false}
        saving={false}
        onUndecodable={() => {}}
        onFill={() => {}}
        onSave={() => {}}
        onRetry={() => {}}
        {...overrides}
      />
    </I18nProvider>,
  );
}

function ready(content: PreviewContent): PreviewState {
  return { status: "ready", content };
}

describe("ViewerBody, by kind (the preview bridge mocked away: the content is handed in)", () => {
  it("labels inspected SVG as source code and disputed executable or size claims as generic File", () => {
    const svg: PreviewState = { status: "ready", content: { kind: "code", text: "<svg/>", truncated: false, language: "html" },
      safety: { detectedType: "svg", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false } };
    expect(viewerFileInfo(sourceOf("bounded-vector.svg", "image/svg+xml"), svg)).toEqual({ kind: "code", icon: "code", language: "html" });
    for (const detectedType of ["executable", "unknown", "png"] as const) {
      const disputed: PreviewState = { status: "ready", content: { kind: "other", reason: "mismatch" },
        safety: { detectedType, dangerous: detectedType === "executable", mismatch: true, previewAllowed: false, archiveRisky: false } };
      const info = viewerFileInfo(sourceOf("photo.jpg.exe", "image/png"), disputed);
      expect(info).toEqual({ kind: "other", icon: "file", language: null });
      const html = body("photo.jpg.exe", "image/png", disputed);
      expect(html).toContain("File \u{b7} 2 KB");
      expect(html).not.toContain("Image \u{b7} 2 KB");
      expect(html).toContain("type or size does not match");
    }
  });
  it("offers a file that is not here its download, a try again and a stop, and never Save", () => {
    const press = { label: "Download", onPress: () => {} }, stop = { label: "Cancel download", onPress: () => {} };
    const remote = body("a.png", "image/png", { status: "loading" }, { transfer: { message: "Not here yet", tone: "neutral", download: press } });
    expect(remote).toContain("Not here yet");
    expect(byRole(remote, "button", "Download")).not.toBeNull();
    expect(byRole(remote, "button", "Save")).toBeNull();
    const waiting = body("a.png", "image/png", { status: "loading" }, { transfer: { message: "Waiting", tone: "neutral", cancel: stop } });
    expect(byRole(waiting, "button", "Cancel download")).not.toBeNull();
    expect(byRole(waiting, "button", "Download")).toBeNull();
  });
  it("shows a spinner with its name while the preview opens", () => {
    const html = body("a.txt", "text/plain", { status: "loading" });
    expect(byRole(html, "status", "Opening the preview\u{2026}")).not.toBeNull();
  });

  it("shows text as plain wrapped text in a named region", () => {
    const html = body("notes.txt", "text/plain", ready({ kind: "text", text: "Packing list\n- film", truncated: false }));
    expect(byRole(html, "region", "Text of notes.txt")).not.toBeNull();
    expect(html).toContain("Packing list\n- film");
    expect(hasPart(html, "viewer-text", "text")).toBe(true);
  });

  it("shows code as numbered lines beside a gutter, every character in the DOM", () => {
    const html = body(
      "main.rs",
      "application/octet-stream",
      ready({ kind: "code", text: "fn main() {}\nlet x = 1;\n", truncated: false, language: "rust" }),
    );
    expect(byRole(html, "region", "Code of main.rs")).not.toBeNull();
    expect(html).toContain("fn main() {}\nlet x = 1;\n");
    // The gutter numbers each line and is hidden from assistive technology.
    expect(html).toMatch(/data-part="gutter" aria-hidden="true" class="hub-has-scope hub-scope-viewer-code hub-has-part hub-part-gutter">1\n2\n</);
    expect(html).toContain("--viewer-code-digits:1");
    expect(hasPart(html, "viewer-code", "chunk")).toBe(true);
  });

  it("shows an image in a stage with a zoom toolbar, its buttons named and waiting for the picture", () => {
    const html = body("shibuya.png", "image/png", ready({ kind: "image", url: "blob:preview/1" }));
    expect(html).toContain('src="blob:preview/1"');
    expect(html).toContain('alt="shibuya.png"');
    expect(byRole(html, "group", "Image shibuya.png")).not.toBeNull();
    for (const name of ["Zoom in", "Zoom out", "Fit to window"]) {
      expect(byRole(html, "button", name), name).not.toBeNull();
    }
    expect(byRole(html, "button", "Actual size (1:1)")).not.toBeNull();
    expect(byRole(html, "group", "Zoom controls")).not.toBeNull();
    expect(byRole(html, "status", "Opening the preview\u{2026}")).not.toBeNull();
  });

  it("shows audio in a themed player: a bare audio element and the app's own controls", () => {
    const html = body("bell.wav", "audio/wav", ready({ kind: "audio", url: "blob:preview/2" }));
    expect(html).toContain('<audio src="blob:preview/2"');
    expect(html).not.toMatch(/<audio[^>]*\scontrols/);
    for (const name of ["Play", "Mute"]) expect(byRole(html, "button", name), name).not.toBeNull();
    expect(byRole(html, "slider", "Position")).not.toBeNull();
    expect(byRole(html, "slider", "Volume")).not.toBeNull();
    expect(byRole(html, "button", "Full screen")).toBeNull();
    expect(byRole(html, "group", "Audio player for bell.wav")).not.toBeNull();
  });

  it("shows video in the same player plus full screen, and never with native controls", () => {
    const html = body("clip.mp4", "video/mp4", ready({ kind: "video", url: "blob:preview/3" }));
    expect(html).toContain('src="blob:preview/3"');
    expect(html).not.toMatch(/<video[^>]*\scontrols/);
    expect(byRole(html, "button", "Play")).not.toBeNull();
    expect(byRole(html, "button", "Full screen")).not.toBeNull();
    expect(byRole(html, "group", "Video player for clip.mp4")).not.toBeNull();
  });

  it("shows anything else as a card with its type, size and Save", () => {
    const html = body("report.pdf", "application/pdf", ready({ kind: "other", reason: "unsupported" }));
    expect(html).toContain("report.pdf");
    expect(html).toContain("Document \u{b7} 2 KB");
    expect(html).toContain("This kind of file has no preview here.");
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).toBeNull();
  });

  it("says a file over the preview limit is too large, and still offers Save", () => {
    const html = body("movie.mp4", "video/mp4", ready({ kind: "other", reason: "too_large" }));
    expect(html).toContain("Too large to preview.");
    expect(byRole(html, "button", "Save")).not.toBeNull();
  });

  it("falls back to the card when the picture or media cannot be decoded here", () => {
    const image = body("odd.heic", "image/heic", ready({ kind: "image", url: "blob:x" }), { undecodable: true });
    expect(image).toContain("This file can&#x27;t be shown here.");
    expect(image).not.toContain("<img");
    const media = body("odd.mkv", "video/x-matroska", ready({ kind: "video", url: "blob:y" }), { undecodable: true });
    expect(media).toContain("This file can&#x27;t be shown here.");
    expect(media).not.toContain("<video");
  });

  it("shows a Save button that is busy while a save runs", () => {
    const html = body("a.zip", "application/zip", ready({ kind: "other", reason: "unsupported" }), { saving: true });
    expect(html).toContain('aria-busy="true"');
  });
});

describe("ViewerBody, when the preview could not be read", () => {
  it("says the file is not on this device yet, without Save or a retry", () => {
    const html = body("a.png", "image/png", { status: "failed", failure: "not_downloaded" });
    expect(byRole(html, "alert")).not.toBeNull();
    expect(html).toContain("This file isn&#x27;t on this device yet.");
    expect(byRole(html, "button", "Save")).toBeNull();
    expect(byRole(html, "button", "Try again")).toBeNull();
  });

  it("says a file the command refused as too large is, with Save", () => {
    const html = body("a.png", "image/png", { status: "failed", failure: "too_large" });
    expect(html).toContain("This file is too large to preview.");
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).toBeNull();
  });

  it("offers Save and Try again after any other failure", () => {
    const html = body("a.png", "image/png", { status: "failed", failure: "failed" });
    expect(html).toContain("The preview couldn&#x27;t be opened.");
    expect(byRole(html, "button", "Save")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("speaks Turkish", () => {
    const html = body("a.png", "image/png", { status: "failed", failure: "not_downloaded" }, {}, "tr");
    expect(html).toContain("Bu dosya hen\u{fc}z bu cihazda de\u{11f}il.");
  });
});

// Test round 1, T16: a picture fetched for a link's embed opens here with no file behind it, so
// the window offers no Save anywhere, whatever state the preview is in.
describe("ViewerBody, without Save", () => {
  const noSave = { onSave: undefined };

  it("shows the card of a file that has no preview without a Save button", () => {
    const html = body("a.zip", "application/zip", ready({ kind: "other", reason: "unsupported" }), noSave);
    expect(html).toContain("This kind of file has no preview here.");
    expect(byRole(html, "button", "Save")).toBeNull();
  });

  it("offers no Save for a file over the preview limit either", () => {
    const html = body("movie.mp4", "video/mp4", ready({ kind: "other", reason: "too_large" }), noSave);
    expect(html).toContain("Too large to preview.");
    expect(byRole(html, "button", "Save")).toBeNull();
  });

  it("still offers Try again after a failure, but no Save", () => {
    const html = body("a.png", "image/png", { status: "failed", failure: "failed" }, noSave);
    expect(byRole(html, "button", "Save")).toBeNull();
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("shows a picture as before", () => {
    const html = body("a.png", "image/png", ready({ kind: "image", url: "blob:preview/1" }), noSave);
    expect(html).toContain('src="blob:preview/1"');
  });
});

describe("ViewerBody, with a hostile file name", () => {
  const HOSTILE = "invoice\u{202e}gnp.exe";

  it("shows and names everything without the bidi override that disguises the extension", () => {
    const states: [string, PreviewState][] = [
      ["text/plain", ready({ kind: "text", text: "x", truncated: false })],
      ["application/octet-stream", ready({ kind: "code", text: "x", truncated: false, language: null })],
      ["image/png", ready({ kind: "image", url: "blob:1" })],
      ["audio/wav", ready({ kind: "audio", url: "blob:2" })],
      ["video/mp4", ready({ kind: "video", url: "blob:3" })],
      ["application/pdf", ready({ kind: "other", reason: "unsupported" })],
    ];
    for (const [mediaType, state] of states) {
      const html = body(HOSTILE, mediaType, state);
      expect(html, mediaType).toContain("gnp.exe");
      expect(html, mediaType).not.toContain("\u{202e}");
    }
  });
});

describe("viewerNote", () => {
  const note = (content: PreviewContent) => viewerNote(content, enCatalog.viewer, UNITS, "en-US");

  it("notes text and code cut at the preview limit", () => {
    expect(note({ kind: "text", text: "x", truncated: true })).toBe(
      "Showing the first 1 MB. Save the file to read the rest.",
    );
    expect(note({ kind: "code", text: "x", truncated: true, language: "rust" })).toContain("Showing the first 1 MB");
  });

  it("notes code that is too long to colour, but not code that simply has no grammar", () => {
    const long = "x".repeat(300_000);
    expect(note({ kind: "code", text: long, truncated: false, language: "rust" })).toBe(
      "Too large to colour; shown as plain text.",
    );
    expect(note({ kind: "code", text: long, truncated: false, language: null })).toBeNull();
    expect(note({ kind: "code", text: "fn main() {}", truncated: false, language: "rust" })).toBeNull();
  });

  it("hints at zoom and pan for an image and says nothing for the rest", () => {
    expect(note({ kind: "image", url: "blob:x" })).toBe("Scroll to zoom, drag to move");
    expect(note({ kind: "text", text: "x", truncated: false })).toBeNull();
    expect(note({ kind: "audio", url: "blob:x" })).toBeNull();
    expect(note({ kind: "other", reason: "unsupported" })).toBeNull();
  });
});
