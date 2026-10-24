import { afterEach, describe, expect, it, vi } from "vitest";

import {
  CODE_HIGHLIGHT_MAX_BYTES,
  PREVIEW_MAX_BYTES,
  TEXT_PREVIEW_MAX_BYTES,
  decodeText,
  loadPreview,
  previewFailure,
  revokePreview,
  type ViewerSource,
} from "./previewContent";

const ENCODER = new TextEncoder();

function buffer(bytes: Uint8Array): ArrayBuffer {
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
}

/** A source whose bridge is mocked: `load` answers `bytes`, or rejects with `error`. */
function source(
  fileName: string,
  mediaType: string,
  bytes: Uint8Array | { error: unknown },
  sizeBytes?: number,
): ViewerSource & { load: ReturnType<typeof vi.fn> } {
  const load = vi.fn(() =>
    "error" in bytes ? Promise.reject(bytes.error) : Promise.resolve(buffer(bytes)),
  );
  return {
    fileName,
    mediaType,
    sizeBytes: sizeBytes ?? ("error" in bytes ? 0 : bytes.length),
    load,
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("previewFailure", () => {
  it("reads the two codes of the scoped preview command", () => {
    expect(previewFailure({ code: "scoped_attachment_not_downloaded" })).toBe("not_downloaded");
    expect(previewFailure({ code: "scoped_attachment_preview_too_large" })).toBe("too_large");
  });

  it("calls every other rejection a failed read", () => {
    expect(previewFailure({ code: "scoped_internal" })).toBe("failed");
    expect(previewFailure({ code: "not_downloaded" })).toBe("failed");
    expect(previewFailure(new Error("boom"))).toBe("failed");
    expect(previewFailure(null)).toBe("failed");
  });
});

describe("decodeText", () => {
  it("decodes UTF-8 and turns every line break into a newline", () => {
    expect(decodeText(ENCODER.encode("a\r\nb\rc\nd \u{e7}"))).toEqual({ text: "a\nb\nc\nd \u{e7}", truncated: false });
  });

  it("drops a UTF-8 byte order mark and reads UTF-16 by its mark", () => {
    expect(decodeText(Uint8Array.of(0xef, 0xbb, 0xbf, 0x68, 0x69)).text).toBe("hi");
    expect(decodeText(Uint8Array.of(0xff, 0xfe, 0x68, 0x00, 0x69, 0x00)).text).toBe("hi");
    expect(decodeText(Uint8Array.of(0xfe, 0xff, 0x00, 0x68, 0x00, 0x69)).text).toBe("hi");
  });

  it("cuts at the preview limit and never leaves a split character behind", () => {
    const line = "\u{e7}".repeat(TEXT_PREVIEW_MAX_BYTES); // two bytes each, 2 MiB in all
    const { text, truncated } = decodeText(ENCODER.encode(line));
    expect(truncated).toBe(true);
    expect(text.length).toBe(TEXT_PREVIEW_MAX_BYTES / 2);
    expect(text).not.toContain("\u{fffd}");
    expect(decodeText(ENCODER.encode("x".repeat(TEXT_PREVIEW_MAX_BYTES))).truncated).toBe(false);
  });
});

describe("loadPreview", () => {
  it("freezes a native-inspected GIF with generic MIME before creating any animated URL", async () => {
    const file = source("opaque.bin", "application/octet-stream", ENCODER.encode("GIF89a fixture"));
    const close = vi.fn();
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 48, close })));
    vi.stubGlobal("document", { createElement: () => ({ width: 0, height: 0,
      getContext: () => ({ drawImage: vi.fn() }),
      toBlob: (done: (blob: Blob) => void) => done(new Blob(["static"], { type: "image/png" })),
    }) });
    const create = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:still");
    let reduce = false;
    const result = await loadPreview({ ...file, inspectSafety: async () => {
      reduce = true; return { detectedType: "gif", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false };
    } }, { reducedMotion: () => reduce });
    expect(result).toMatchObject({ ok: true, content: { kind: "image", url: "blob:still", gif: true } });
    expect(create).toHaveBeenCalledOnce();
    expect(create.mock.calls[0]?.[0]).toHaveProperty("type", "image/png");
    expect(close).toHaveBeenCalledOnce();
  });
  it("shows plain text with its text", async () => {
    const result = await loadPreview(source("notes.txt", "text/plain", ENCODER.encode("packing list\n")));
    expect(result).toEqual({ ok: true, content: { kind: "text", text: "packing list\n", truncated: false } });
  });

  it("notes a text cut at the limit", async () => {
    const big = ENCODER.encode("x".repeat(TEXT_PREVIEW_MAX_BYTES + 10));
    const result = await loadPreview(source("big.log", "text/plain", big));
    expect(result.ok && result.content.kind === "text" && result.content.truncated).toBe(true);
    expect(result.ok && result.content.kind === "text" && result.content.text.length).toBe(TEXT_PREVIEW_MAX_BYTES);
  });

  it("gives code its grammar", async () => {
    const result = await loadPreview(source("main.rs", "application/octet-stream", ENCODER.encode("fn main() {}\n")));
    expect(result).toEqual({
      ok: true,
      content: { kind: "code", text: "fn main() {}\n", truncated: false, language: "rust" },
    });
  });

  it("shows a binary file that claims to be text as no preview", async () => {
    const result = await loadPreview(source("data.txt", "text/plain", Uint8Array.of(0x50, 0x4b, 0x00, 0x01)));
    expect(result).toEqual({ ok: true, content: { kind: "other", reason: "unsupported" } });
  });

  it("wraps an image, audio and video in an object URL typed for their kind", async () => {
    const blobs: Blob[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => {
      blobs.push(blob as Blob);
      return `blob:preview/${blobs.length}`;
    });
    const png = await loadPreview(source("a.png", "image/png", Uint8Array.of(1, 2, 3)));
    const wav = await loadPreview(source("a.wav", "application/octet-stream", Uint8Array.of(1)));
    const mp4 = await loadPreview(source("a.mp4", "video/mp4", Uint8Array.of(1)));
    expect(png).toEqual({ ok: true, content: { kind: "image", url: "blob:preview/1" } });
    expect(wav).toEqual({ ok: true, content: { kind: "audio", url: "blob:preview/2" } });
    expect(mp4).toEqual({ ok: true, content: { kind: "video", url: "blob:preview/3" } });
    expect(blobs.map((blob) => blob.type)).toEqual(["image/png", "audio/wav", "video/mp4"]);
    expect(blobs[0]?.size).toBe(3);
  });

  it("labels an image that claims no type by its extension, and shows SVG as source, never as an image", async () => {
    const blobs: Blob[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => {
      blobs.push(blob as Blob);
      return "blob:preview/x";
    });
    await loadPreview(source("photo.PNG", "application/octet-stream", Uint8Array.of(1)));
    expect(blobs[0]?.type).toBe("image/png");
    const svg = await loadPreview(source("logo.svg", "image/svg+xml", ENCODER.encode("<svg/>")));
    expect(svg).toEqual({
      ok: true,
      content: { kind: "code", text: "<svg/>", truncated: false, language: "html" },
    });
    expect(blobs).toHaveLength(1);
  });

  it("asks for nothing when there is no preview to show", async () => {
    const pdf = source("a.pdf", "application/pdf", Uint8Array.of(1));
    expect(await loadPreview(pdf)).toEqual({ ok: true, content: { kind: "other", reason: "unsupported" } });
    expect(pdf.load).not.toHaveBeenCalled();
  });

  it("never requests an attachment over 100 MiB", async () => {
    const huge = source("clip.mp4", "video/mp4", Uint8Array.of(1), PREVIEW_MAX_BYTES + 1);
    expect(await loadPreview(huge)).toEqual({ ok: true, content: { kind: "other", reason: "too_large" } });
    expect(huge.load).not.toHaveBeenCalled();
    const edge = source("clip.mp4", "video/mp4", Uint8Array.of(1), PREVIEW_MAX_BYTES);
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:preview/edge");
    await loadPreview(edge);
    expect(edge.load).toHaveBeenCalledTimes(1);
  });

  it("reports why a read failed", async () => {
    const gone = await loadPreview(source("a.png", "image/png", { error: { code: "scoped_attachment_not_downloaded" } }));
    expect(gone).toEqual({ ok: false, failure: "not_downloaded" });
    const big = await loadPreview(source("a.png", "image/png", { error: { code: "scoped_attachment_preview_too_large" } }));
    expect(big).toEqual({ ok: false, failure: "too_large" });
    const other = await loadPreview(source("a.png", "image/png", { error: { code: "scoped_internal" } }));
    expect(other).toEqual({ ok: false, failure: "failed" });
  });
});

describe("revokePreview", () => {
  it("frees a media view's object URL and nothing else", () => {
    const revoke = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    revokePreview({ kind: "image", url: "blob:preview/1" });
    revokePreview({ kind: "text", text: "x", truncated: false });
    revokePreview({ kind: "other", reason: "unsupported" });
    expect(revoke).toHaveBeenCalledTimes(1);
    expect(revoke).toHaveBeenCalledWith("blob:preview/1");
  });
});

describe("limits", () => {
  it("are the ones the brief names", () => {
    expect(PREVIEW_MAX_BYTES).toBe(100 * 1024 * 1024);
    expect(TEXT_PREVIEW_MAX_BYTES).toBe(1024 * 1024);
    expect(CODE_HIGHLIGHT_MAX_BYTES).toBeLessThan(TEXT_PREVIEW_MAX_BYTES);
  });
});
