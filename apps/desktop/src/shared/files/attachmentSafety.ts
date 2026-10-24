import { detectFileKind, type FileKindInfo } from "./fileKind";

/** Local inspection of authenticated plaintext; these fields are never sent to a peer. */
export const DETECTED_ATTACHMENT_TYPES = ["png", "jpeg", "gif", "webp", "audio", "video", "svg", "html", "text", "executable", "archive", "unknown"] as const;
export type DetectedAttachmentType = (typeof DETECTED_ATTACHMENT_TYPES)[number];
export interface AttachmentSafety {
  detectedType: DetectedAttachmentType;
  dangerous: boolean;
  mismatch: boolean;
  previewAllowed: boolean;
}

export type AttachmentFetchPurpose = "automatic" | "manual";

/** Local fetch/export intent. Mutable message metadata is not part of attachment identity. */
export interface ExpectedAttachmentMetadata {
  readonly fileName: string;
  readonly mediaType: string;
  readonly plaintextBytes: number;
}
type MetadataSource = { fileName: string; mediaType: string } & ({ plaintextBytes: number } | { sizeBytes: number });
export function attachmentMetadataSnapshot(source: MetadataSource): ExpectedAttachmentMetadata {
  return Object.freeze({ fileName: source.fileName, mediaType: source.mediaType,
    plaintextBytes: "plaintextBytes" in source ? source.plaintextBytes : source.sizeBytes });
}
export function attachmentMetadataKey(source: MetadataSource): string {
  const value = attachmentMetadataSnapshot(source);
  return JSON.stringify([value.fileName, value.mediaType, value.plaintextBytes]);
}

// Kept in step with native attachment_safety.rs. This is an immediate name
// warning only; authenticated byte inspection is authoritative once downloaded.
export const DANGEROUS_ATTACHMENT_EXTENSIONS = new Set((
  "exe msi msp bat cmd ps1 psm1 psd1 vbs vbe js jse mjs cjs py pyw rb pl perl php lua wsf wsh hta sct msc scf application appref-ms appx appxbundle msix msixbundle xll jar scr com cpl dll so dylib desktop lnk url iso img app dmg pkg sh bash zsh fish ksh csh tcsh command workflow scpt applescript docm dotm xlsm xltm xlam xlsb pptm potm ppam ppsm sldm chm reg inf gadget"
).split(" "));

const INVISIBLE = /[\p{Cc}\p{Cf}]/gu;

/** Assess the basename the export uses, including Windows trailing dots/spaces. */
export function assessmentFileName(fileName: string): string {
  return fileName.replace(INVISIBLE, "").split(/[\\/]/u).pop()?.replace(/[.\s]+$/u, "").toLowerCase() ?? "";
}

export function dangerousAttachmentName(fileName: string): boolean {
  const name = assessmentFileName(fileName);
  const dot = name.lastIndexOf(".");
  const extension = dot < 0 ? "" : name.slice(dot + 1);
  return DANGEROUS_ATTACHMENT_EXTENSIONS.has(extension) || /[\p{Cc}\p{Cf}]/u.test(fileName);
}

// Kept in step with native `newcomer_risky_file` (attachment_safety.rs): archives, programs and
// pages, besides the dangerous names. Native enforces the rule; this only words the card.
const NEWCOMER_RISKY_EXTENSIONS = new Set((
  "zip rar 7z tar gz tgz bz2 tbz2 xz txz zst lz lzh lha arj ace cab cpio z " +
  "jar docx xlsx pptx docm xlsm pptm odt ods odp exe dll scr com cpl lnk html htm xhtml"
).split(" "));

/** Whether a file from a newcomer on probation is held back, by its declared name and type. */
export function newcomerRiskyFile(fileName: string, mediaType: string): boolean {
  const name = assessmentFileName(fileName);
  const dot = name.lastIndexOf(".");
  const type = mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
  return dangerousAttachmentName(fileName) || (dot >= 0 && NEWCOMER_RISKY_EXTENSIONS.has(name.slice(dot + 1))) ||
    type === "text/html" || type === "application/xhtml+xml" ||
    ["zip", "compressed", "x-tar", "gzip", "executable", "msdownload"].some((part) => type.includes(part));
}

/** A newcomer's message holds its risky files for at most a day: probation ends a day after the join. */
export const NEWCOMER_HOLD_MS = 24 * 60 * 60 * 1000;

/** Claims never override a contradictory signature or the native preview bound. */
export function attachmentPreviewInfo(fileName: string, mediaType: string, safety: AttachmentSafety | null): FileKindInfo {
  const claimed = detectFileKind(fileName, mediaType);
  if (safety === null) return claimed;
  if (safety.mismatch || safety.detectedType === "executable") return { kind: "other", icon: "file", language: null };
  if (!safety.previewAllowed) return { kind: "other", icon: claimed.icon, language: null };
  switch (safety.detectedType) {
    case "png": case "jpeg": case "gif": case "webp":
      return { kind: "image", icon: "image", language: null };
    // Untrusted SVG is markup: it shows as escaped source, never as an image.
    case "svg": return { kind: "code", icon: "code", language: "html" };
    case "audio": case "video":
      return claimed.kind === "audio" || claimed.kind === "video" ? claimed : { kind: safety.detectedType, icon: safety.detectedType, language: null };
    case "html": return { kind: "code", icon: "code", language: "html" };
    case "text": return claimed.kind === "code" ? claimed : { kind: "text", icon: "text", language: null };
    default: return { kind: "other", icon: claimed.icon, language: null };
  }
}

/** Native recognition alone cannot prove a vector or browser codec is previewable. */
export function attachmentNeedsSaveConfirm(fileName: string, mediaType: string, safety: AttachmentSafety | null, previewUnavailable = false): boolean {
  return previewUnavailable || dangerousAttachmentName(fileName) || safety === null || safety.dangerous || safety.mismatch ||
    safety.detectedType === "svg" || safety.detectedType === "audio" || safety.detectedType === "video" ||
    attachmentPreviewInfo(fileName, mediaType, safety).kind === "other";
}

/** Full, non-masquerading text. Invisible controls are disclosed instead of silently hiding data. */
export function visibleAttachmentName(fileName: string): string {
  return fileName.replace(INVISIBLE, (character) => `[U+${character.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}]`);
}
