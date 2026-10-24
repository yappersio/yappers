import nativeSafetySource from "../../../../../crates/hub-app/src/attachment_safety.rs?raw";
import { describe, expect, it } from "vitest";
import { DANGEROUS_ATTACHMENT_EXTENSIONS, assessmentFileName, attachmentHandoffMime, inspectedAttachmentDangerous, attachmentNeedsSaveConfirm, attachmentPreviewInfo, dangerousAttachmentName, newcomerRiskyFile, visibleAttachmentName, type AttachmentSafety } from "./attachmentSafety";

const safe: AttachmentSafety = { detectedType: "text", dangerous: false, mismatch: false, previewAllowed: true, archiveRisky: false };
describe("received attachment assessment", () => {
  it("matches the native dangerous suffix golden list exactly", () => {
    const list = nativeSafetySource.match(/DANGEROUS_ATTACHMENT_EXTENSIONS: &str = "([^"]+)"/)![1]!;
    expect([...DANGEROUS_ATTACHMENT_EXTENSIONS].sort()).toEqual(list.split(" ").sort());
  });
  it.each(["photo.jpg.exe", "PHOTO.PNG.EXE.", "photo.png.exe ", ".exe", "a.mjs", "a.hta", "a.xll", "a.appref-ms", "photo.ex\u200be", "invoice\u202egnp.exe"])("warns about export-equivalent dangerous name %s", (name) => {
    expect(dangerousAttachmentName(name)).toBe(true);
  });
  it("does not turn an ordinary unknown or extensionless file into an executable", () => {
    for (const name of ["notes.txt", "photo.png", "exe", "README", "a.unknown"]) expect(dangerousAttachmentName(name)).toBe(false);
    expect(assessmentFileName("photo.jpg.exe. ")).toBe("photo.jpg.exe");
  });
  it("discloses invisible controls and retains the entire double-extension name", () => {
    const name = `${"very-long-".repeat(30)}invoice\u202egnp.exe`;
    const visible = visibleAttachmentName(name);
    expect(visible).toContain("[U+202E]gnp.exe");
    expect(visible.startsWith("very-long-".repeat(30))).toBe(true);
    expect(visible).not.toContain("\u202e");
  });
  it("never lets an image claim override executable or mismatched inspected content", () => {
    const executable: AttachmentSafety = { detectedType: "executable", dangerous: true, mismatch: true, previewAllowed: false, archiveRisky: false };
    expect(attachmentPreviewInfo("cute.png", "image/png", executable)).toEqual({ kind: "other", icon: "file", language: null });
    expect(attachmentNeedsSaveConfirm("cute.png", "image/png", executable)).toBe(true);
    expect(attachmentNeedsSaveConfirm("a.txt", "text/plain", safe)).toBe(false);
    expect(attachmentNeedsSaveConfirm("a.txt", "text/plain", null)).toBe(true);
    expect(attachmentNeedsSaveConfirm("a.txt", "text/plain", safe, true)).toBe(true);
  });
  it("confirms unvalidated SVG and AV while preserving their supported media renderer", () => {
    expect(attachmentNeedsSaveConfirm("a.svg", "image/svg+xml", { ...safe, detectedType: "svg" })).toBe(true);
    expect(attachmentNeedsSaveConfirm("a.aiff", "audio/aiff", { ...safe, detectedType: "audio" })).toBe(true);
    expect(attachmentNeedsSaveConfirm("a.mp4", "video/mp4", { ...safe, detectedType: "video" })).toBe(true);
    expect(attachmentPreviewInfo("a.weba", "audio/webm", { ...safe, detectedType: "video" }).kind).toBe("audio");
    expect(attachmentPreviewInfo("a.ogv", "video/ogg", { ...safe, detectedType: "audio" }).kind).toBe("video");
  });
  it("shows SVG as source and holds a newcomer's archives, programs and pages, as native does", () => {
    expect(attachmentPreviewInfo("a.svg", "image/svg+xml", { ...safe, detectedType: "svg" })).toEqual({ kind: "code", icon: "code", language: "html" });
    for (const [name, type] of [["setup.exe", "application/octet-stream"], ["a.zip", "application/octet-stream"], ["a.tar.gz", "application/gzip"],
      ["a.7z", ""], ["page.htm", "text/html"], ["archive", "application/zip"], ["photo.jpg‮.exe", "image/jpeg"], ["notes.docx", ""]]) {
      expect(newcomerRiskyFile(name!, type!)).toBe(true);
    }
    for (const [name, type] of [["photo.jpg", "image/jpeg"], ["notes.txt", "text/plain"], ["song.mp3", "audio/mpeg"], ["report.pdf", "application/pdf"]]) {
      expect(newcomerRiskyFile(name!, type!)).toBe(false);
    }
  });
  it("hands another app the inspected type, never a claim the bytes do not back (G6)", () => {
    const as = (detectedType: AttachmentSafety["detectedType"], extra: Partial<AttachmentSafety> = {}): AttachmentSafety =>
      ({ ...safe, detectedType, ...extra });
    expect(attachmentHandoffMime("image/png", as("jpeg"))).toBe("image/jpeg");
    expect(attachmentHandoffMime("application/pdf", as("unknown"))).toBe("application/pdf");
    expect(attachmentHandoffMime("audio/mpeg", as("audio"))).toBe("audio/mpeg");
    expect(attachmentHandoffMime("video/mp4", as("audio"))).toBe("application/octet-stream");
    for (const [claimed, safety] of [
      ["application/vnd.android.package-archive", as("archive")],
      ["image/svg+xml", as("svg")],
      ["text/html", as("html")],
      ["application/pdf", as("unknown", { mismatch: true })],
      ["application/zip", as("archive", { archiveRisky: true })],
      ["application/x-msdownload", as("executable", { dangerous: true })],
      ["application/pdf", null],
    ] as const) {
      expect(attachmentHandoffMime(claimed, safety)).toBe("application/octet-stream");
    }
    expect(inspectedAttachmentDangerous("tools.zip", as("archive", { archiveRisky: true }))).toBe(true);
    expect(inspectedAttachmentDangerous("app.apk", null)).toBe(true);
  });
});
