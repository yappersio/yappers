import { describe, expect, it, vi } from "vitest";
import { loadPreview, PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";
const source = (changes: Partial<ViewerSource> = {}): ViewerSource => ({ fileName: "cute.png", mediaType: "image/png", sizeBytes: 10, load: vi.fn(async () => new ArrayBuffer(10)), ...changes });
describe("authenticated type before preview", () => {
  it("does not load or create an image for PE disguised as PNG", async () => {
    const file = source({ inspectSafety: async () => ({ detectedType: "executable", dangerous: true, mismatch: true, previewAllowed: false, archiveRisky: false }) });
    const result = await loadPreview(file);
    expect(result.ok && result.content).toEqual({ kind: "other", reason: "mismatch" });
    expect(file.load).not.toHaveBeenCalled();
  });
  it.each([
    ["backend_unavailable", "failed"],
    ["scoped_attachment_not_downloaded", "not_downloaded"],
    ["scoped_attachment_preview_unsupported", "failed"],
  ] as const)("fails closed without a fabricated type verdict after inspection error %s", async (code, failure) => {
    const file = source({ inspectSafety: async () => { throw { code }; } });
    expect(await loadPreview(file)).toEqual({ ok: false, failure });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("drops a late safe verdict when the target changed before the inspection returned", async () => {
    let finish!: (value: Awaited<ReturnType<NonNullable<ViewerSource["inspectSafety"]>>>) => void;
    let current = true;
    const file = source({
      actionTarget: { key: "old:file", isCurrent: () => current },
      inspectSafety: () => new Promise((resolve) => { finish = resolve; }),
    });
    const pending = loadPreview(file);
    current = false;
    finish({ detectedType: "png", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false });
    expect(await pending).toEqual({ ok: false, failure: "not_downloaded" });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("drops a late inspection error when its viewer closed", async () => {
    let fail!: (reason: unknown) => void;
    let open = true;
    const file = source({ inspectSafety: () => new Promise((_, reject) => { fail = reject; }) });
    const pending = loadPreview(file, { live: () => open });
    open = false;
    fail({ code: "backend_unavailable" });
    expect(await pending).toEqual({ ok: false, failure: "not_downloaded" });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("keeps an actual unsupported inspected format opaque without retrying a byte read", async () => {
    const file = source({ fileName: "notes.pdf", mediaType: "application/pdf",
      inspectSafety: async () => ({ detectedType: "unknown", dangerous: false,
        mismatch: false, previewAllowed: false, archiveRisky: false }),
    });
    expect(await loadPreview(file)).toMatchObject({ ok: true,
      content: { kind: "other", reason: "unsupported" } });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("keeps the above-cap no-request rule before prefix inspection", async () => {
    const inspectSafety = vi.fn(async () => ({ detectedType: "png" as const, dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false }));
    const file = source({ sizeBytes: PREVIEW_MAX_BYTES + 1, inspectSafety });
    expect(await loadPreview(file)).toEqual({ ok: true, content: { kind: "other", reason: "too_large" } });
    expect(inspectSafety).not.toHaveBeenCalled(); expect(file.load).not.toHaveBeenCalled();
  });
  it("treats native unsupported content as no-preview, not a network retry", async () => {
    const file = source({ inspectSafety: async () => ({ detectedType: "png", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false }), load: async () => { throw { code: "dm_attachment_preview_unsupported" }; } });
    const result = await loadPreview(file);
    expect(result.ok && result.content).toEqual({ kind: "other", reason: "unsupported" });
  });
  it("types native's clean copy by its bytes, not by the peer's file", async () => {
    const blobs: Blob[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => { blobs.push(blob as Blob); return "blob:clean"; });
    const jpeg = Uint8Array.of(0xff, 0xd8, 0xff, 0xe0).buffer;
    const file = source({ fileName: "photo.webp", mediaType: "image/webp", load: vi.fn(async () => jpeg),
      inspectSafety: async () => ({ detectedType: "webp", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false }) });
    expect(await loadPreview(file)).toEqual({ ok: true, content: { kind: "image", url: "blob:clean" },
      safety: { detectedType: "webp", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false } });
    expect(blobs.map((blob) => blob.type)).toEqual(["image/jpeg"]);
  });
  it("shows a clean GIF animated, and a GIF too large to animate as a still with its note", async () => {
    const blobs: Blob[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => { blobs.push(blob as Blob); return "blob:gif"; });
    const gifSafety = { detectedType: "gif" as const, dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false };
    const animated = source({ fileName: "a.gif", mediaType: "image/gif", inspectSafety: async () => gifSafety,
      load: vi.fn(async () => new TextEncoder().encode("GIF89a\u0001\u0000").buffer as ArrayBuffer) });
    expect(await loadPreview(animated)).toMatchObject({ ok: true, content: { kind: "image", url: "blob:gif", gif: true } });
    const still = source({ fileName: "a.gif", mediaType: "image/gif", inspectSafety: async () => gifSafety,
      load: vi.fn(async () => Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10).buffer) });
    const result = await loadPreview(still);
    expect(result).toMatchObject({ ok: true, content: { kind: "image", url: "blob:gif", still: true } });
    expect(blobs.map((blob) => blob.type)).toEqual(["image/gif", "image/png"]);
  });
  it("shows an inspected SVG as escaped source, never as an image", async () => {
    const markup = new TextEncoder().encode("<svg onload='x()'/>");
    const file = source({ fileName: "logo.svg", mediaType: "image/svg+xml", load: vi.fn(async () => markup.buffer as ArrayBuffer),
      inspectSafety: async () => ({ detectedType: "svg", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false }) });
    expect(await loadPreview(file)).toMatchObject({ ok: true, content: { kind: "code", text: "<svg onload='x()'/>", language: "html" } });
  });
  it("does not read or publish old-account attachment bytes", async () => {
    const file = source({ actionTarget: { key: "old:message:file", isCurrent: () => false } });
    expect(await loadPreview(file)).toEqual({ ok: false, failure: "not_downloaded" });
    expect(file.load).not.toHaveBeenCalled();
  });
});
