import type { ExpectedAttachmentMetadata } from "../files/attachmentSafety";
import { attachmentAccountIsCurrent } from "../ui/viewer/attachmentActions";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { requestAndroidNative } from "./androidNative";
import { isIosRuntime } from "./iosRuntime";
import {
  androidAttachmentRuntime as isAndroid,
  saveAndroidExport as saveOnAndroid,
  viewAndroidExport as viewOnAndroid,
} from "../../mobile/androidAttachmentActions";

export function mobileAttachmentRuntime(): boolean { return isAndroid() || isIosRuntime(); }

type ExportReceipt = { destination: string };
type NativeSave = { destination: string | null; requestId?: string | null };
function changed(): Error { return Object.assign(new Error("Attachment target changed"), { code: "attachment_save_intent_changed" }); }
function currentTarget(isCurrent: () => boolean): () => boolean {
  const load = canonicalStore.getState().loadState;
  const accountId = load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account.accountId : null;
  return () => accountId !== null && attachmentAccountIsCurrent(accountId) && isCurrent();
}
async function discard(requestId?: string | null, path?: string) {
  try { await requestAndroidNative("files.discard", { ...(requestId ? { requestId } : {}), ...(path ? { path } : {}) }); } catch { /* Native owns bounded cache cleanup. */ }
}

/** The iOS share sheet opens after the authenticated Rust export creates a private cache file. */
export async function saveMobileExport<T extends ExportReceipt>(exportFile: () => Promise<T | null>, expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean = () => true): Promise<T | null> {
  if (!isIosRuntime()) return saveOnAndroid(exportFile, expected, isCurrent);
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

/** `mime` is the type the other app is handed: the inspected one (`attachmentHandoffMime`), never
 * the sender's claim alone. */
export async function viewMobileExport(exportFile: () => Promise<ExportReceipt | null>, expected: ExpectedAttachmentMetadata,
  isCurrent: () => boolean, mime: string): Promise<void> {
  if (!isIosRuntime()) return viewOnAndroid(exportFile, expected, isCurrent, mime);
  const current = currentTarget(isCurrent);
  if (!current()) throw changed();
  const staged = await exportFile();
  if (!staged) return;
  try {
    if (!current()) throw changed();
    await requestAndroidNative("files.view", { path: staged.destination, mime });
  } catch (error) { await discard(null, staged.destination); throw error; }
}
