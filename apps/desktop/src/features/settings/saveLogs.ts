// Save logs (test round 1, T26; owner finding #74): Settings > About's second way to take the
// diagnostics out of the app -- with the desktop's current and previous sessions' logs, in a file
// the user picks through the native save dialog (`saveLogs` in `saveFilesBridge.ts`). The desktop
// writes the file, decrypts the rotated logs, and cuts the secrets out of them; this only makes
// the report, waits, and words the outcome.
//
// Every outcome is one of four: the file was written (the notice names it), the user cancelled
// the dialog (nothing is said: they know), it failed (the notice says why in plain words), or on
// Android, which has no save path to name, the written file went to the system share sheet (#58;
// the sheet itself is the answer).

import { commandErrorCode } from "../../bridge/backend";
import { exportLogs, saveLogs, type LogExportInput, type SavedFile } from "../../bridge/saveFilesBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ToastOptions } from "../../shared/ui/overlay/toast";
import { requestAndroidNative } from "../../shared/platform/androidNative";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { isIosRuntime } from "../../shared/platform/iosRuntime";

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
  filterName: string,
  save: (report: string, filterName: string) => Promise<SavedFile | null> = saveLogs,
  share: ((path: string) => Promise<unknown>) | null = isMobileRuntime() ? shareOnMobile : null,
): Promise<SaveLogsResult> {
  return runSaveAction(async () => save(await makeReport(), filterName), share);
}

/** The ZIP export uses the same native handoff and outcome handling as Save logs. */
export function runExportLogs(input: LogExportInput, filterName: string): Promise<SaveLogsResult> {
  return runSaveAction(() => exportLogs(input, filterName), isMobileRuntime() ? shareOnMobile : null);
}

async function runSaveAction(
  save: () => Promise<SavedFile | null>,
  share: ((path: string) => Promise<unknown>) | null,
): Promise<SaveLogsResult> {
  try {
    const saved = await save();
    if (saved === null) return { kind: "cancelled" };
    if (share !== null) {
      const response = await share(saved.destination);
      if (typeof response === "object" && response !== null &&
        "destination" in response && response.destination === null) return { kind: "cancelled" };
      return { kind: "shared" };
    }
    return { kind: "saved", destination: saved.destination };
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  }
}

/** Both native bridges share the same transport; iOS uses its completion-aware save action. */
async function shareOnMobile(path: string): Promise<unknown> {
  if (isIosRuntime()) {
    let requestId: string | undefined;
    try {
      ({ requestId } = await requestAndroidNative<{ requestId: string }>("files.save", { prepareOnly: true }));
      return await requestAndroidNative("files.save", { requestId, path });
    } finally {
      await requestAndroidNative("files.discard", { requestId, path }).catch(() => undefined);
    }
  }
  return requestAndroidNative("files.share", { path, mime: path.endsWith(".zip") ? "application/zip" : "text/plain" });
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
