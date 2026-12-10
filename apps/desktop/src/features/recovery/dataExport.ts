// "Export my data" on the startup error screen (disk full or an I/O failure): the desktop copies
// the failed account's data folder into a folder the person picks, and this only words the
// outcome. Cancelling the picker says nothing.

import { commandErrorCode, exportDataFolder, type DataExportResult } from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import type { ToastOptions } from "../../shared/ui/overlay/toast";

/** The startup failures whose screen offers the export: the disk, not the data, is the trouble. */
export const DATA_EXPORT_CODES: ReadonlySet<string> = new Set([
  "store_io_failed",
  "store_disk_full",
]);

export type DataExportOutcome =
  | { kind: "exported"; result: DataExportResult }
  | { kind: "cancelled" }
  | { kind: "failed"; code: string };

/** Runs the export; never throws. */
export async function runDataExport(
  run: () => Promise<DataExportResult | null> = exportDataFolder,
): Promise<DataExportOutcome> {
  try {
    const result = await run();
    return result === null ? { kind: "cancelled" } : { kind: "exported", result };
  } catch (error) {
    return { kind: "failed", code: commandErrorCode(error) };
  }
}

export function dataExportNotice(
  outcome: DataExportOutcome,
  text: MessageCatalog["recovery"],
): ToastOptions | null {
  switch (outcome.kind) {
    case "cancelled":
      return null;
    case "failed":
      return { tone: "danger", title: text.exportDataFailed(outcome.code), owner: "data-export" };
    case "exported":
      return outcome.result.failed === 0
        ? { tone: "positive", title: text.exportDataDone(outcome.result.destination), owner: "data-export" }
        : {
            tone: "danger",
            title: text.exportDataPartial(outcome.result.destination, outcome.result.failed),
            owner: "data-export",
          };
  }
}
