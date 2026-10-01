import { describe, expect, it, vi } from "vitest";
import { loadPreview, PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";
const source = (changes: Partial<ViewerSource> = {}): ViewerSource => ({ fileName: "cute.png", mediaType: "image/png", sizeBytes: 10, load: vi.fn(async () => new ArrayBuffer(10)), ...changes });
describe("authenticated type before preview", () => {
  it("does not load or create an image for PE disguised as PNG", async () => {
    const file = source({ inspectSafety: async () => ({ detectedType: "executable", dangerous: true, mismatch: true, previewAllowed: false }) });
    const result = await loadPreview(file);
    expect(result.ok && result.content).toEqual({ kind: "other", reason: "mismatch" });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("fails closed to a no-preview card when authenticated inspection fails", async () => {
    const file = source({ inspectSafety: async () => { throw { code: "scoped_attachment_not_downloaded" }; } });
    expect(await loadPreview(file)).toEqual({ ok: true, content: { kind: "other", reason: "unsupported" } });
    expect(file.load).not.toHaveBeenCalled();
  });
  it("keeps the above-cap no-request rule before prefix inspection", async () => {
    const inspectSafety = vi.fn(async () => ({ detectedType: "png" as const, dangerous: false, mismatch: false, previewAllowed: true }));
    const file = source({ sizeBytes: PREVIEW_MAX_BYTES + 1, inspectSafety });
    expect(await loadPreview(file)).toEqual({ ok: true, content: { kind: "other", reason: "too_large" } });
    expect(inspectSafety).not.toHaveBeenCalled(); expect(file.load).not.toHaveBeenCalled();
  });
  it("treats native unsupported content as no-preview, not a network retry", async () => {
    const file = source({ inspectSafety: async () => ({ detectedType: "png", dangerous: false, mismatch: false, previewAllowed: true }), load: async () => { throw { code: "dm_attachment_preview_unsupported" }; } });
    const result = await loadPreview(file);
    expect(result.ok && result.content).toEqual({ kind: "other", reason: "unsupported" });
  });
  it("does not read or publish old-account attachment bytes", async () => {
    const file = source({ actionTarget: { key: "old:message:file", isCurrent: () => false } });
    expect(await loadPreview(file)).toEqual({ ok: false, failure: "not_downloaded" });
    expect(file.load).not.toHaveBeenCalled();
  });
});
