// Save logs (test round 1, T26): Settings > About's second way to take the diagnostics out of the
// app -- with the desktop's recent log, in a file the user picks through the native save dialog
// (`saveLogs` in `saveFilesBridge.ts`). The desktop writes the file and cuts the secrets out of
// it; this only makes the report, waits, and words the outcome.
//
// Every outcome is one of four: the file was written (the notice names it), the user cancelled
// the dialog (nothing is said: they know), it failed (the notice says why in plain words), or on
// Android, which has no save path to name, the written file went to the system share sheet (#58;
// the sheet itself is the answer).

import { commandErrorCode } from "../../bridge/backend";
import { saveLogs, type SavedFile } from "../../bridge/saveFilesBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ToastOptions } from "../../shared/ui/overlay/toast";
import { requestAndroidNative } from "../../shared/platform/androidNative";

export type SaveLogsResult =
  | { kind: "saved"; destination: string }
  | { kind: "shared" }
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

/**
 * Makes the report and hands it to the save dialog; never throws. `makeReport` reads the
 * diagnostics anew, so the file is never older than the click.
 */
export async function runSaveLogs(
  makeReport: () => Promise<string>,
  save: (report: string) => Promise<SavedFile | null> = saveLogs,
  share: ((path: string) => Promise<unknown>) | null = onAndroid() ? shareOnAndroid : null,
): Promise<SaveLogsResult> {
  try {
    const saved = await save(await makeReport());
    if (saved === null) return { kind: "cancelled" };
    if (share !== null) {
      await share(saved.destination);
      return { kind: "shared" };
    }
    return { kind: "saved", destination: saved.destination };
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  }
}

function onAndroid(): boolean {
  return /Android/iu.test(globalThis.navigator?.userAgent ?? "");
}

/** Android: the file the desktop staged goes to the share sheet (`files.share`). */
function shareOnAndroid(path: string): Promise<unknown> {
  return requestAndroidNative("files.share", { path, mime: "text/plain" });
}

/** What to tell the user about an outcome: nothing after a cancel or a share. */
export function saveLogsNotice(
  result: SaveLogsResult,
  text: MessageCatalog["diagnostics"],
): ToastOptions | null {
  switch (result.kind) {
    case "saved":
      return { tone: "positive", title: text.logsSaved(result.destination), owner: "save-logs" };
    case "failed":
      return { tone: "danger", title: text.saveLogsFailed(result.code), owner: "save-logs" };
    case "shared":
    case "cancelled":
      return null;
  }
}
