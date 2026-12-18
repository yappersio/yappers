import { isMobileRuntime } from "../shared/platform/mobileRuntime";
// Save-file bridge (test round 1, T26 and J): the two commands that open the native save dialog
// and write a file the user picks. Mirrors `save_logs` and `save_recovery_words`, registered from
// `src-tauri/src/lib.rs` and defined in `src-tauri/src/save_file_commands.rs`.
//
// Each answers `null` when the user cancelled the dialog -- not a failure -- and otherwise the
// path the file was written to. The webview never touches the file system: the desktop opens the
// dialog and writes the file, and cuts the secrets out of the logs. A refusal is `{ code }`:
// `save_file_unavailable`, `save_file_busy` (a dialog is open already), `save_file_write_failed`,
// `save_logs_diagnostics_too_large` and `recovery_words_invalid`.

import { invoke } from "@tauri-apps/api/core";

import { saveViaAndroidPicker } from "../mobile/androidAttachmentActions";
import { encodeBase64 } from "./base64";
import { BridgeValidationError } from "./commandErrors";
import { assertNonEmptyString, exactKeys, record } from "./scopedValidation";
import type { LookId } from "../shared/theme/experiences";
import type { Locale } from "../i18n/types";

/** A file the desktop wrote. */
export interface SavedFile {
  /** Where it is: the path the user picked. */
  destination: string;
}

export interface LogExportInput {
  look: LookId;
  locale: Locale;
}

/** The backend alone reads log files, redacts them, and chooses the export destination. */
export async function exportLogs(input: LogExportInput, filterName: string): Promise<SavedFile | null> {
  return invoke<unknown>("export_logs", { input, filterName }).then(parseSavedFile);
}

/**
 * The diagnostics `report` and the recent logs as one redacted ZIP, as bytes for a chat attachment
 * (the hidden `/send-diags`): nothing is written to disk and no dialog opens.
 */
export async function diagnosticsArchive(input: LogExportInput, report: string): Promise<Uint8Array> {
  const value = await invoke<unknown>("diagnostics_archive", { input, report });
  if (!(value instanceof ArrayBuffer) || value.byteLength === 0) {
    throw new BridgeValidationError("Diagnostics archive response is invalid");
  }
  return new Uint8Array(value);
}

function parseSavedFile(value: unknown): SavedFile | null {
  if (value === null) return null;
  const response = record(value, "Saved file response");
  exactKeys(response, ["destination"], "Saved file response");
  assertNonEmptyString(response.destination, "Saved file response destination");
  return { destination: response.destination };
}

/**
 * Saves `diagnostics` (the plain-text report of `diagnosticsReport`) with the desktop's current
 * and previous sessions' logs to a file the user picks. The host decrypts the rotated log files
 * and cuts every secret shaped text out of the file. `null`: the user cancelled.
 */
export async function saveLogs(diagnostics: string, filterName: string): Promise<SavedFile | null> {
  return invoke<unknown>("save_logs", { diagnostics, filterName }).then(parseSavedFile);
}

/**
 * Saves a Space template JSON file under `filterName` to a file the user picks. The content is at
 * most 1 MiB; `null`: the user cancelled.
 */
export async function saveSpaceTemplate(
  content: string,
  filterName: string,
): Promise<SavedFile | null> {
  assertNonEmptyString(content, "content");
  const stage = () => invoke<unknown>("save_space_template", { content, filterName }).then(parseSavedFile);
  if (isMobileRuntime()) {
    const saved = await saveViaAndroidPicker("space-template.json", "application/json", stage);
    return saved === null ? null : { destination: saved.name };
  }
  return stage();
}

/**
 * Saves a sticker pack zip (the sticker pack maker's file) to a file the user picks, named
 * `<packId>.zip`; `null`: the user cancelled. Android stages it for the system picker, as the
 * other mobile file saves do.
 */
export async function saveStickerPack(bytes: Uint8Array, packId: string): Promise<SavedFile | null> {
  if (isMobileRuntime()) {
    const saved = await saveViaAndroidPicker(`${packId}.zip`, "application/zip", () =>
      invoke<unknown>("save_sticker_pack", { data: encodeBase64(bytes), packId }).then(parseSavedFile));
    return saved === null ? null : { destination: saved.name };
  }
  return invoke<unknown>("save_sticker_pack", bytes, { headers: { "x-yappers-pack-id": packId } }).then(parseSavedFile);
}

/**
 * Saves the recovery `words` (12 or 24, separated by blanks) under `header` (the warning, in the
 * reader's language) to a file the user picks. The desktop checks that the words are a recovery
 * phrase before it asks where to save. `null`: the user cancelled.
 */
export async function saveRecoveryWords(words: string, header: string, filterName: string): Promise<SavedFile | null> {
  assertNonEmptyString(words, "words");
  const stage = () => invoke<unknown>("save_recovery_words", { words, header, filterName }).then(parseSavedFile);
  // Android: the system picker chooses the document; the result names it (#pickers).
  if (isMobileRuntime()) {
    const saved = await saveViaAndroidPicker("yappers-recovery-words.txt", "text/plain", stage);
    return saved === null ? null : { destination: saved.name };
  }
  return stage();
}
