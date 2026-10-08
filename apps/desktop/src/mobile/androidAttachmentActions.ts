import { requestAndroidNative } from "../shared/platform/androidNative";
import type { ExpectedAttachmentMetadata } from "../shared/files/attachmentSafety";
import { canonicalStore } from "../state/canonical/canonicalStore";
import { attachmentAccountIsCurrent } from "../shared/ui/viewer/attachmentActions";

export function androidAttachmentRuntime(): boolean { return /Android/iu.test(globalThis.navigator?.userAgent ?? ""); }
type ExportReceipt = { destination: string };
type NativeSave = { destination: string | null; requestId?: string | null };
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
  const prepared = await requestAndroidNative<NativeSave>("files.save", { prepareOnly: true, suggestedName: expected.fileName, mime: expected.mediaType });
  if (!prepared.requestId) return null;
  let staged: T | null = null;
  try {
    if (!current()) throw changed();
    staged = await exportFile();
    if (!staged) return null;
    if (!current()) throw changed();
    const saved = await requestAndroidNative<NativeSave>("files.save", { requestId: prepared.requestId, path: staged.destination });
    if (!current()) throw changed();
    return saved.destination === null ? null : { ...staged, destination: saved.destination };
  } finally { await discard(prepared.requestId, staged?.destination); }
}

/** Only called after the same received-file trust confirmation as Save. No preview.load path. */
export async function viewAndroidExport(exportFile: () => Promise<ExportReceipt | null>, expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean): Promise<void> {
  const current = currentTarget(isCurrent);
  if (!androidAttachmentRuntime() || !current()) throw changed();
  const staged = await exportFile();
  if (!staged) return;
  try {
    if (!current()) throw changed();
    await requestAndroidNative("files.view", { path: staged.destination, mime: expected.mediaType });
  } catch (error) { await discard(null, staged.destination); throw error; }
  // Native retains the granted source until external activity return or its bounded TTL.
}
