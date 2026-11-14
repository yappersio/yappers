// The recovery job's commands (`src-tauri/src/salvage_commands.rs`, DTOs in
// `src-tauri/src/state/salvage.rs`): the journal's status, a scan, the selected import, the skip,
// and the Settings > Storage list and deletion. Every answer is checked before the screens read it;
// category labels and note codes come from the backend but the UI words them from its own catalogs.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

/** The job states the recovery screen knows. */
export const SALVAGE_STATES = [
  "unavailable",
  "available",
  "scanned",
  "importing",
  "completed",
  "skipped",
  "cancelled",
  "failed",
] as const;
export type SalvageState = (typeof SALVAGE_STATES)[number];

/** Every stable result a salvage category can report, whatever its note code says. */
export const SALVAGE_OUTCOMES = [
  "imported",
  "noted",
  "skipped",
  "failed",
  "not_found",
  "another_version",
  "unreadable",
] as const;
export type SalvageOutcome = (typeof SALVAGE_OUTCOMES)[number];

/** Every reason a `noted` category can carry; the UI words each one itself. */
export const SALVAGE_NOTE_CODES = [
  "account_already_restored",
  "database_unreadable",
  "file_index_unreadable",
  "file_store_missing",
  "reissued_after_device_change",
] as const;
export type SalvageNoteCode = (typeof SALVAGE_NOTE_CODES)[number];

/** One category's result, as `SalvageCategoryDto` serializes it. */
export interface SalvageCategory {
  key: string;
  /** The backend's English label; screens use their own catalog by `key`. */
  label: string;
  read: number;
  damaged: number;
  skipped: number;
  bytes: number;
  done: boolean;
  available: boolean;
  anotherVersion: boolean;
  unreadable: boolean;
  notFound: boolean;
  /** What the category actually did; `noteCode` says why when this is `noted`. */
  outcome: SalvageOutcome;
  noteCode: SalvageNoteCode | null;
}

/** One moved-aside folder in Settings > Storage. */
export interface OldData {
  path: string;
  name: string;
  bytes: number;
  modifiedMs: number | null;
  hasDatabase: boolean;
  hasVault: boolean;
}

/** What `salvage_status` answers. */
export interface SalvageStatus {
  state: SalvageState;
  source: string | null;
  accountId: string | null;
  oldDeviceId: string | null;
  oldDeviceGeneration: number | null;
  rootReadable: boolean;
  rootNeedsPassword: boolean;
  deviceReadable: boolean;
  categories: SalvageCategory[];
  error: string | null;
  /** When a completed recovery reminds the person that the old folder still exists. */
  reminderAtMs: number | null;
  updatedAtMs: number;
}

function optionalString(value: unknown, field: string): string | null {
  if (value !== null && typeof value !== "string") {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function optionalCount(value: unknown, field: string): number | null {
  if (value === null) return null;
  assertSafeCount(value, field);
  return value;
}

/** Parses one category row; anything else is a validation error. */
export function parseSalvageCategory(value: unknown): SalvageCategory {
  const category = record(value, "Salvage category");
  exactKeys(
    category,
    [
      "key",
      "label",
      "read",
      "damaged",
      "skipped",
      "bytes",
      "done",
      "available",
      "another_version",
      "unreadable",
      "not_found",
      "outcome",
      "note_code",
    ],
    "Salvage category",
  );
  if (typeof category.key !== "string" || category.key.length === 0) {
    throw new BridgeValidationError("Salvage category key is invalid");
  }
  if (typeof category.label !== "string") {
    throw new BridgeValidationError("Salvage category label is invalid");
  }
  assertSafeCount(category.read, "Salvage category read");
  assertSafeCount(category.damaged, "Salvage category damaged");
  assertSafeCount(category.skipped, "Salvage category skipped");
  assertSafeCount(category.bytes, "Salvage category bytes");
  assertBoolean(category.done, "Salvage category done");
  assertBoolean(category.available, "Salvage category available");
  assertBoolean(category.another_version, "Salvage category another_version");
  assertBoolean(category.unreadable, "Salvage category unreadable");
  assertBoolean(category.not_found, "Salvage category not_found");
  assertClosedValue(
    category.outcome,
    SALVAGE_OUTCOMES,
    "Salvage category outcome",
  );
  let noteCode: SalvageNoteCode | null = null;
  if (category.note_code !== null) {
    const value = category.note_code;
    assertClosedValue(value, SALVAGE_NOTE_CODES, "Salvage category note_code");
    noteCode = value;
  }
  return {
    key: category.key,
    label: category.label,
    read: category.read,
    damaged: category.damaged,
    skipped: category.skipped,
    bytes: category.bytes,
    done: category.done,
    available: category.available,
    anotherVersion: category.another_version,
    unreadable: category.unreadable,
    notFound: category.not_found,
    outcome: category.outcome,
    noteCode,
  };
}

/** Parses the status the backend sent; a shape change is a validation error. */
export function parseSalvageStatus(value: unknown): SalvageStatus {
  const status = record(value, "Salvage status");
  exactKeys(
    status,
    [
      "state",
      "source",
      "account_id",
      "old_device_id",
      "old_device_generation",
      "root_readable",
      "root_needs_password",
      "device_readable",
      "categories",
      "error",
      "reminder_at_ms",
      "updated_at_ms",
    ],
    "Salvage status",
  );
  assertClosedValue(status.state, SALVAGE_STATES, "Salvage status state");
  const source = optionalString(status.source, "Salvage status source");
  const accountId = optionalString(status.account_id, "Salvage status account_id");
  const oldDeviceId = optionalString(status.old_device_id, "Salvage status old_device_id");
  const oldDeviceGeneration = optionalCount(
    status.old_device_generation,
    "Salvage status old_device_generation",
  );
  assertBoolean(status.root_readable, "Salvage status root_readable");
  assertBoolean(status.root_needs_password, "Salvage status root_needs_password");
  assertBoolean(status.device_readable, "Salvage status device_readable");
  const categories = array(status.categories, "Salvage status categories").map(
    parseSalvageCategory,
  );
  const error = optionalString(status.error, "Salvage status error");
  const reminderAtMs = optionalCount(status.reminder_at_ms, "Salvage status reminder_at_ms");
  assertSafeCount(status.updated_at_ms, "Salvage status updated_at_ms");
  return {
    state: status.state,
    source,
    accountId,
    oldDeviceId,
    oldDeviceGeneration,
    rootReadable: status.root_readable,
    rootNeedsPassword: status.root_needs_password,
    deviceReadable: status.device_readable,
    categories,
    error,
    reminderAtMs,
    updatedAtMs: status.updated_at_ms,
  };
}

/** Parses one moved-aside folder; anything else is a validation error. */
export function parseOldData(value: unknown): OldData {
  const row = record(value, "Old data");
  exactKeys(
    row,
    ["path", "name", "bytes", "modified_ms", "has_database", "has_vault"],
    "Old data",
  );
  if (typeof row.path !== "string" || row.path.length === 0) {
    throw new BridgeValidationError("Old data path is invalid");
  }
  if (typeof row.name !== "string" || row.name.length === 0) {
    throw new BridgeValidationError("Old data name is invalid");
  }
  assertSafeCount(row.bytes, "Old data bytes");
  const modifiedMs = optionalCount(row.modified_ms, "Old data modified_ms");
  assertBoolean(row.has_database, "Old data has_database");
  assertBoolean(row.has_vault, "Old data has_vault");
  return {
    path: row.path,
    name: row.name,
    bytes: row.bytes,
    modifiedMs,
    hasDatabase: row.has_database,
    hasVault: row.has_vault,
  };
}

/** The journal, or the source the move left behind. It never fails in the host. */
export async function salvageStatus(): Promise<SalvageStatus> {
  return invoke<unknown>("salvage_status").then(parseSalvageStatus);
}

/** Reads the old folder and writes the journal; refuses with a `salvage_*` code. */
export async function salvageScan(): Promise<SalvageStatus> {
  return invoke<unknown>("salvage_scan").then(parseSalvageStatus);
}

/**
 * Starts or resumes the chosen categories and returns while the job is `importing`; progress is
 * read with `salvageStatus`. `password` opens an old vault that asks for one.
 */
export async function salvageImport(
  categories: readonly string[],
  password?: string,
): Promise<SalvageStatus> {
  return invoke<unknown>(
    "salvage_import",
    password === undefined ? { categories } : { categories, password },
  ).then(parseSalvageStatus);
}

/** Marks the job skipped for good; the request file and the old folder stay. */
export async function salvageSkip(): Promise<SalvageStatus> {
  return invoke<unknown>("salvage_skip").then(parseSalvageStatus);
}

/** Every moved-aside folder beside this data folder. */
export async function listOldData(): Promise<OldData[]> {
  return invoke<unknown>("list_old_data").then((value) =>
    array(value, "Old data list").map(parseOldData),
  );
}

/** Deletes one moved-aside folder after destroying its keys first. */
export async function deleteOldData(path: string): Promise<void> {
  await invoke<unknown>("delete_old_data", { path });
}
