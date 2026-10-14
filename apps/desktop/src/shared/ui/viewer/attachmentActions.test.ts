import { describe, expect, it, vi } from "vitest";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import type { Confirm, ConfirmRequest } from "../overlay/useConfirm";
import { attachmentSavedNotice, attachmentSaveError, revealAttachmentSafely, saveAttachmentSafely } from "./attachmentActions";
import { PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";
const source: ViewerSource = { fileName: "report.pdf", mediaType: "application/pdf", sizeBytes: 5, senderName: "Sam", load: async () => new ArrayBuffer(0) };
function confirmer(accept: boolean, before: () => void = () => {}): { confirm: Confirm; requests: ConfirmRequest<unknown>[] } {
  const requests: ConfirmRequest<unknown>[] = [];
  return { requests, confirm: (async (request: ConfirmRequest<unknown>) => {
    requests.push(request); before();
    if (!accept) return { status: "cancelled" };
    const result = await request.action?.(new AbortController().signal);
    return result?.ok === false ? { status: "cancelled" } : { status: "confirmed", value: result?.value };
  }) as Confirm };
}
describe("received attachment confirmation boundary", () => {
  it.each(["en", "tr"] as const)("keeps a failed folder reveal's safe code in %s feedback", async (locale) => {
    const failed = vi.fn();
    const reveal = vi.fn(async () => { throw { code: "future_reveal_error", message: "Store(Debug { secret: 42 })" }; });
    const shown = await revealAttachmentSafely({ source, destination: "/tmp/file", confirm: confirmer(true).confirm,
      text: (locale === "tr" ? trCatalog : enCatalog).viewer.safety, dangerous: false, reveal, locale, onFailure: failed });
    expect(shown).toBe(false);
    expect(failed).toHaveBeenCalledOnce();
    expect(failed.mock.calls[0]?.[0]).toContain(`${locale === "tr" ? "Ayrıntı kodu" : "Detail code"}: future_reveal_error`);
    expect(failed.mock.calls[0]?.[0]).not.toContain("secret");
  });
  it.each([enCatalog, trCatalog])("keeps the received-source reminder after a validated PNG, JPEG or text save skips confirmation", async (messages) => {
    for (const file of [
      { fileName: "photo.png", mediaType: "image/png", detectedType: "png" as const },
      { fileName: "photo.jpg", mediaType: "image/jpeg", detectedType: "jpeg" as const },
      { fileName: "notes.txt", mediaType: "text/plain", detectedType: "text" as const },
    ]) {
      const asked = confirmer(true);
      const result = await saveAttachmentSafely({ source: { ...source, ...file,
        inspectSafety: async () => ({ detectedType: file.detectedType, dangerous: false, mismatch: false, previewAllowed: true }) },
        confirm: asked.confirm, text: messages.viewer.safety,
        save: async () => ({ ok: true, destination: `/saved/${file.fileName}` }) });
      expect(asked.requests).toHaveLength(0);
      expect(result).toEqual({ ok: true, destination: `/saved/${file.fileName}` });
      if (result.ok && result.destination !== null) {
        const saved = messages.viewer.saved(result.destination);
        expect(attachmentSavedNotice(saved, messages.viewer.safety.trust, true)).toContain(saved);
        expect(attachmentSavedNotice(saved, messages.viewer.safety.trust, true)).toContain(messages.viewer.safety.trust);
      }
    }
  });
  it.each([enCatalog, trCatalog])("leaves own-upload successful save feedback free of the received-source reminder", (messages) => {
    const saved = messages.viewer.saved("/saved/my-photo.png");
    expect(attachmentSavedNotice(saved, messages.viewer.safety.trust, false)).toBe(saved);
  });
  it.each([enCatalog, trCatalog])("names sender and full unsupported filename and asks before save", async (messages) => {
    const asked = confirmer(false); const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/a" }));
    await saveAttachmentSafely({ source, confirm: asked.confirm, text: messages.viewer.safety, save });
    expect(asked.requests[0]?.title).toContain("Sam");
    expect(asked.requests[0]?.title).toContain("report.pdf");
    expect(asked.requests[0]?.description).toContain(messages.viewer.safety.trust);
    expect(save).not.toHaveBeenCalled();
  });
  it("executes only the approved save callback and keeps dangerous files danger-toned", async () => {
    const asked = confirmer(true); const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/a.exe" }));
    expect(await saveAttachmentSafely({ source: { ...source, fileName: "photo.jpg.exe" }, confirm: asked.confirm, text: enCatalog.viewer.safety, save })).toEqual({ ok: true, destination: "/tmp/a.exe" });
    expect(asked.requests[0]?.tone).toBe("danger");
    expect(asked.requests[0]?.initialFocus).toBe("cancel");
    expect(save).toHaveBeenCalledTimes(1);
  });
  it("cannot save when account/attachment changes during confirmation or inspection", async () => {
    let current = true; const asked = confirmer(true, () => { current = false; });
    const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/a" }));
    await saveAttachmentSafely({ source, confirm: asked.confirm, text: enCatalog.viewer.safety, save, target: { key: "account:message:file", isCurrent: () => current } });
    expect(save).not.toHaveBeenCalled();
    expect(asked.requests[0]?.target?.isCurrent()).toBe(false);
  });
  it("SVG/native recognition and failed media decode still require the no-preview save question", async () => {
    const asked = confirmer(false); const save = vi.fn(async () => ({ ok: true as const, destination: null }));
    await saveAttachmentSafely({ source: { ...source, fileName: "a.svg", mediaType: "image/svg+xml", inspectSafety: async () => ({ detectedType: "svg", dangerous: false, mismatch: false, previewAllowed: true }) }, confirm: asked.confirm, text: enCatalog.viewer.safety, save });
    await saveAttachmentSafely({ source: { ...source, fileName: "a.png", mediaType: "image/png", inspectSafety: async () => ({ detectedType: "png", dangerous: false, mismatch: false, previewAllowed: true }) }, previewUnavailable: true, confirm: asked.confirm, text: enCatalog.viewer.safety, save });
    expect(asked.requests).toHaveLength(2);
    expect(save).not.toHaveBeenCalled();
  });
  it.each([enCatalog, trCatalog])("asks before direct oversized and unvalidated AV saves without claiming they cannot preview", async (messages) => {
    for (const media of [
      { fileName: "large.png", mediaType: "image/png", sizeBytes: PREVIEW_MAX_BYTES + 1, detectedType: "png" as const },
      { fileName: "recording.aiff", mediaType: "audio/aiff", sizeBytes: 5, detectedType: "audio" as const },
      { fileName: "recording.mkv", mediaType: "video/x-matroska", sizeBytes: 5, detectedType: "video" as const },
    ]) {
      const asked = confirmer(false);
      const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/a" }));
      const load = vi.fn(async () => new ArrayBuffer(0));
      await saveAttachmentSafely({ source: { ...source, ...media, load,
        inspectSafety: async () => ({ detectedType: media.detectedType, dangerous: false, mismatch: false, previewAllowed: true }) },
        confirm: asked.confirm, text: messages.viewer.safety, save });
      expect(asked.requests).toHaveLength(1);
      expect(asked.requests[0]?.title).toBe(messages.viewer.safety.saveTitle(media.fileName, "Sam"));
      expect(asked.requests[0]?.description).toBe(messages.viewer.safety.trust);
      expect(asked.requests[0]?.tone).toBe("neutral");
      expect(load).not.toHaveBeenCalled();
      expect(save).not.toHaveBeenCalled();
    }
  });
  it("uses the viewer cap boundary and permits an oversized native-valid file only after approval", async () => {
    const imageSource = { ...source, fileName: "large.png", mediaType: "image/png", sizeBytes: PREVIEW_MAX_BYTES,
      inspectSafety: async () => ({ detectedType: "png" as const, dangerous: false, mismatch: false, previewAllowed: true }) };
    const asked = confirmer(true);
    const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/large.png" }));
    await saveAttachmentSafely({ source: imageSource, confirm: asked.confirm, text: enCatalog.viewer.safety, save });
    expect(asked.requests).toHaveLength(0);
    await saveAttachmentSafely({ source: { ...imageSource, sizeBytes: PREVIEW_MAX_BYTES + 1 }, confirm: asked.confirm, text: enCatalog.viewer.safety, save });
    expect(asked.requests).toHaveLength(1);
    expect(save).toHaveBeenCalledTimes(2);
  });
  it("dangerous reveal is confirmed, sender-named, cancellable and calls no executable opener", async () => {
    const asked = confirmer(false); const reveal = vi.fn(async () => {});
    expect(await revealAttachmentSafely({ source: { ...source, fileName: "photo.jpg.exe" }, destination: "/tmp/a.exe", dangerous: true, text: enCatalog.viewer.safety, confirm: asked.confirm, reveal })).toBeNull();
    expect(asked.requests[0]?.title).toContain("Sam");
    expect(asked.requests[0]?.tone).toBe("danger");
    expect(reveal).not.toHaveBeenCalled();
  });
  it("keeps OS protection failure explicit without an unsafe bypass", () => {
    const protectedFailure = enCatalog.dmFiles.errorMessage("attachment_protection_failed");
    expect(attachmentSaveError("attachment_protection_failed", protectedFailure, enCatalog.viewer.safety)).toBe("The file's safety protection failed. Try saving it again before opening it.");
    expect(attachmentSaveError("other", "ordinary failure", enCatalog.viewer.safety)).toBe("ordinary failure");
    expect(attachmentSaveError("attachment_save_intent_changed", enCatalog.dmFiles.errorMessage("attachment_save_intent_changed"), enCatalog.viewer.safety)).toBe("This file's details changed. Choose the file again before continuing.");
  });
  it("passes the frozen raw press-time descriptor to export, including invisible filename controls", async () => {
    const original = { ...source, fileName: "notes\u061c.js", mediaType: "application/javascript", sizeBytes: 12 };
    const save = vi.fn(async (_expected: { fileName: string; mediaType: string; plaintextBytes: number }) => ({ ok: true as const, destination: "/tmp/notes.js" }));
    await saveAttachmentSafely({ source: original, confirm: confirmer(true).confirm, text: enCatalog.viewer.safety, save });
    expect(save).toHaveBeenCalledWith({ fileName: "notes\u061c.js", mediaType: "application/javascript", plaintextBytes: 12 });
    expect(Object.isFrozen(save.mock.calls[0]?.[0])).toBe(true);
  });
  it.each(["inspection", "confirmation"] as const)("refuses a same-ID descriptor change during %s", async (stage) => {
    for (const field of ["fileName", "mediaType", "sizeBytes"] as const) {
      const current: ViewerSource = { ...source };
      const change = () => { if (field === "sizeBytes") current.sizeBytes += 1;
        else current[field] = field === "fileName" ? "notes.js" : "application/javascript"; };
      if (stage === "inspection") current.inspectSafety = async () => { change(); return { detectedType: "text", dangerous: false, mismatch: false, previewAllowed: true }; };
      const asked = confirmer(true, stage === "confirmation" ? change : () => {});
      const save = vi.fn(async () => ({ ok: true as const, destination: "/tmp/a" }));
      expect(await saveAttachmentSafely({ source: current, confirm: asked.confirm, text: enCatalog.viewer.safety, save })).toEqual({ ok: false, message: enCatalog.viewer.safety.targetChanged });
      expect(save).not.toHaveBeenCalled();
    }
  });
  it("drops a late export success after same-ID metadata changes and keeps the native intent unchanged", async () => {
    const current: ViewerSource = { ...source, fileName: "notes.txt", mediaType: "text/plain", sizeBytes: 12,
      inspectSafety: async () => ({ detectedType: "text", dangerous: false, mismatch: false, previewAllowed: true }) };
    const save = vi.fn(async (expected: { fileName: string; mediaType: string; plaintextBytes: number }) => {
      current.fileName = "notes.js";
      current.mediaType = "application/javascript";
      expect(expected).toEqual({ fileName: "notes.txt", mediaType: "text/plain", plaintextBytes: 12 });
      return { ok: true as const, destination: "/tmp/notes.js" };
    });
    expect(await saveAttachmentSafely({ source: current, confirm: confirmer(true).confirm, text: enCatalog.viewer.safety, save }))
      .toEqual({ ok: false, message: enCatalog.viewer.safety.targetChanged });
    expect(save).toHaveBeenCalledTimes(1);
  });
  it.each([enCatalog, trCatalog])("describes mismatched file details including size in the save question", async (messages) => {
    const asked = confirmer(false);
    const save = vi.fn(async () => ({ ok: true as const, destination: null }));
    await saveAttachmentSafely({ source: { ...source, fileName: "photo.png", mediaType: "image/png", sizeBytes: 1,
      inspectSafety: async () => ({ detectedType: "png", dangerous: false, mismatch: true, previewAllowed: false }) },
      confirm: asked.confirm, text: messages.viewer.safety, save });
    expect(asked.requests[0]?.description).toContain(messages.viewer.safety.mismatch);
    expect(messages.viewer.safety.mismatch).toContain(messages === enCatalog ? "size" : "boyutu");
    expect(messages.viewer.safety.mismatchLabel).toBe(messages === enCatalog ? "File details mismatch" : "Dosya bilgileri eşleşmiyor");
    expect(save).not.toHaveBeenCalled();
  });
});
