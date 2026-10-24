import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { cachedAttachmentSafety, inspectAttachmentContent, invalidateAttachmentSafety, revealSavedAttachment } from "./attachmentSafetyBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const target = { kind: "directMessage" as const, peerAccountId: "b".repeat(64), deliveryId: "d".repeat(32), contentId: "c".repeat(64) };
const account = "a".repeat(64);
const metadata = { fileName: "notes.txt", mediaType: "text/plain", plaintextBytes: 5 };
const report = { detectedType: "executable", dangerous: true, mismatch: true, previewAllowed: false, archiveRisky: false };
beforeEach(() => { vi.mocked(invoke).mockReset(); invalidateAttachmentSafety(account, target); });
describe("attachment safety local IPC", () => {
  it("uses authorized message IDs without accepting file paths or original bytes", async () => {
    vi.mocked(invoke).mockResolvedValue(report);
    expect(await inspectAttachmentContent(target)).toEqual(report);
    expect(invoke).toHaveBeenCalledWith("attachment_content_safety", { target });
    await expect(inspectAttachmentContent({ ...target, destination: "/tmp/exe" } as typeof target)).rejects.toThrow();
  });
  it.each([{ ...report, dangerous: "true" }, { ...report, detectedType: "shell-safe" }, { ...report, previewAllowed: 1 }, { ...report, path: "/tmp/a" }])("rejects an unrecognized safety report", async (value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(inspectAttachmentContent(target)).rejects.toThrow();
  });
  it("shares immutable target inspection and invalidates on GC or account change", async () => {
    vi.mocked(invoke).mockResolvedValue(report);
    await Promise.all([cachedAttachmentSafety(account, target, metadata), cachedAttachmentSafety(account, { ...target }, { ...metadata })]);
    expect(invoke).toHaveBeenCalledTimes(1);
    invalidateAttachmentSafety(account, target);
    await cachedAttachmentSafety(account, target, metadata);
    expect(invoke).toHaveBeenCalledTimes(2);
    await cachedAttachmentSafety("e".repeat(64), target, metadata);
    expect(invoke).toHaveBeenCalledTimes(3);
  });
  it("reinspects changed name, MIME or size on the same IDs while descriptor clones share one read", async () => {
    vi.mocked(invoke).mockResolvedValue(report);
    for (const version of [metadata, { ...metadata, fileName: "notes.js" },
      { ...metadata, mediaType: "application/javascript" }, { ...metadata, plaintextBytes: 6 }]) {
      await Promise.all([cachedAttachmentSafety(account, target, version), cachedAttachmentSafety(account, { ...target }, { ...version })]);
    }
    expect(invoke).toHaveBeenCalledTimes(4);
    invalidateAttachmentSafety(account, target);
    await cachedAttachmentSafety(account, target, metadata);
    await cachedAttachmentSafety(account, target, { ...metadata, fileName: "notes.js" });
    expect(invoke).toHaveBeenCalledTimes(6);
  });
  it("reveals only through native recorded-export authorization and never openPath", async () => {
    vi.mocked(invoke).mockResolvedValue(undefined);
    await revealSavedAttachment("C:\\Downloads\\photo.jpg.exe");
    expect(invoke).toHaveBeenCalledWith("attachment_reveal_saved", { destination: "C:\\Downloads\\photo.jpg.exe" });
    await expect(revealSavedAttachment("relative.exe")).rejects.toThrow();
    await expect(revealSavedAttachment("https://example.com/exe")).rejects.toThrow();
    expect(vi.mocked(invoke).mock.calls.every(([command]) => command === "attachment_reveal_saved")).toBe(true);
  });
});
