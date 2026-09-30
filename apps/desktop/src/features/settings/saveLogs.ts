// Save logs (test round 1, T26): Settings > About's second way to take the diagnostics out of the
// app -- with the desktop's recent log, in a file the user picks through the native save dialog
// (`saveLogs` in `saveFilesBridge.ts`). The desktop writes the file and cuts the secrets out of
// it; this only makes the report, waits, and words the outcome.
//
// Every outcome is one of three: the file was written (the notice names it), the user cancelled
// the dialog (nothing is said: they know), or it failed (the notice says why in plain words).

import { commandErrorCode } from "../../bridge/backend";
import { saveLogs, type SavedFile } from "../../bridge/saveFilesBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ToastOptions } from "../../shared/ui/overlay/toast";

export type SaveLogsResult =
  | { kind: "saved"; destination: string }
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

/**
 * Makes the report and hands it to the save dialog; never throws. `makeReport` reads the
 * diagnostics anew, so the file is never older than the click.
 */
export async function runSaveLogs(
  makeReport: () => Promise<string>,
  save: (report: string) => Promise<SavedFile | null> = saveLogs,
): Promise<SaveLogsResult> {
  try {
    const saved = await save(await makeReport());
    if (saved === null) return { kind: "cancelled" };
    return { kind: "saved", destination: saved.destination };
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  }
}

/** What to tell the user about an outcome: nothing after a cancel. */
export function saveLogsNotice(
  result: SaveLogsResult,
  text: MessageCatalog["diagnostics"],
): ToastOptions | null {
  switch (result.kind) {
    case "saved":
      return { tone: "positive", title: text.logsSaved(result.destination), owner: "save-logs" };
    case "failed":
      return { tone: "danger", title: text.saveLogsFailed(result.code), owner: "save-logs" };
    case "cancelled":
      return null;
  }
}
