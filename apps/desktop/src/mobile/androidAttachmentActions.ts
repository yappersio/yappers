import { requestAndroidNative } from "../shared/platform/androidNative";
import { isIosRuntime } from "../shared/platform/iosRuntime";
import type { ExpectedAttachmentMetadata } from "../shared/files/attachmentSafety";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { attachmentAccountIsCurrent } from "../shared/ui/viewer/attachmentActions";

export function androidAttachmentRuntime(): boolean { return /Android/iu.test(globalThis.navigator?.userAgent ?? ""); }
type ExportReceipt = { destination: string };
type NativeSave = { destination: string | null; requestId?: string | null; name?: string | null };
function changed(): Error { return Object.assign(new Error("Attachment target changed"), { code: "attachment_save_intent_changed" }); }
function currentTarget(isCurrent: () => boolean) {
  const load = canonicalStore.getState().loadState;
  const accountId = load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account.accountId : null;
  return () => accountId !== null && attachmentAccountIsCurrent(accountId) && isCurrent();
}
async function discard(requestId?: string | null, path?: string) {
  try { await requestAndroidNative("files.discard", { ...(requestId ? { requestId } : {}), ...(path ? { path } : {}) }); } catch { /* Native TTL cleans exact owned leftovers. */ }
}

/** Picker first: no plaintext exists before explicit destination selection. Fresh authenticated
 * Rust export follows the caller's mounted-target check; native copies only its owned URI token. */
export async function saveAndroidExport<T extends ExportReceipt>(exportFile: () => Promise<T | null>, expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean = () => true): Promise<T | null> {
  if (!androidAttachmentRuntime()) return exportFile();
  const current = currentTarget(isCurrent);
  if (!current()) throw changed();
  const saved = await saveViaAndroidPicker(expected.fileName, expected.mediaType, exportFile, () => { if (!current()) throw changed(); });
  return saved === null ? null : saved.receipt;
}

/**
 * The system "save to" picker first, then `stage` writes the file into the app's private export
 * cache, then the native side copies it into the picked document and deletes it (#pickers:
 * account backup, recovery words, attachments). `check` runs between the steps and may throw to
 * stop. `name` is the picked document's display name, for the result line.
 */
export async function saveViaAndroidPicker<T extends ExportReceipt>(fileName: string, mediaType: string,
  stage: () => Promise<T | null>, check: () => void = () => undefined): Promise<{ receipt: T; name: string } | null> {
  const method = isIosRuntime() ? "files.export" : "files.save";
  const prepared = await requestAndroidNative<NativeSave>(method, { prepareOnly: true, suggestedName: fileName, mime: mediaType });
  if (!prepared.requestId) return null;
  let staged: T | null = null;
  try {
    check();
    staged = await stage();
    if (!staged) return null;
    check();
    const saved = await requestAndroidNative<NativeSave>(method, { requestId: prepared.requestId, path: staged.destination });
    check();
    return saved.destination === null ? null : { receipt: { ...staged, destination: saved.destination }, name: saved.name || fileName };
  } finally { await discard(prepared.requestId, staged?.destination); }
}

/** The system "open" picker: the path of the private copy of the picked document, `null` when cancelled. */
export async function openViaAndroidPicker(): Promise<string | null> {
  const opened = await requestAndroidNative<{ path: string | null }>("files.open");
  return typeof opened.path === "string" && opened.path.length > 0 ? opened.path : null;
}

/** Only called after the same received-file trust confirmation as Save. No preview.load path.
 * `mime` is the inspected type; `application/octet-stream` is handed as it is, never re-derived
 * from the file's extension. */
export async function viewAndroidExport(exportFile: () => Promise<ExportReceipt | null>, _expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean, mime: string): Promise<void> {
  const current = currentTarget(isCurrent);
  if (!androidAttachmentRuntime() || !current()) throw changed();
  const staged = await exportFile();
  if (!staged) return;
  try {
    if (!current()) throw changed();
    await requestAndroidNative("files.view", { path: staged.destination, mime });
  } catch (error) { await discard(null, staged.destination); throw error; }
  // Native retains the granted source until external activity return or its bounded TTL.
}
