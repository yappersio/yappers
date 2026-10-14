import { BridgeValidationError } from "./commandErrors";
// App health bridge (R-STORE-8): mirrors `get_app_health`, registered from
// `src-tauri/src/lib.rs` and defined in `src-tauri/src/app_health_commands.rs`
// (the shape in `src-tauri/src/state/app_health.rs`). What the store's checks
// found, how full the content storage is, and the network subsystems the
// running network runs without; `attention` names what the shell's health
// notice says, decided by the backend.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const HEALTH_ATTENTION = ["store_degraded", "storage_full", "subsystem_stopped"] as const;
export type HealthAttention = (typeof HEALTH_ATTENTION)[number];

export interface StoreTableHealth {
  table: string;
  state: "repaired" | "degraded";
  reason: string;
}

export interface StorageHealth {
  budgetBytes: number;
  ownBytes: number;
  cacheBytes: number;
  pendingBytes: number;
  /** The user's own content alone exceeds the budget. */
  full: boolean;
}

export interface StoreHealth {
  tables: StoreTableHealth[];
  deferredAuditsDone: boolean;
  storage: StorageHealth;
}

export interface SubsystemHealth {
  subsystem: string;
  error: string;
  /** False once the network stopped retrying it. */
  retrying: boolean;
}

export interface AppHealth {
  /** `null` when the store could not be read for it. */
  store: StoreHealth | null;
  subsystems: SubsystemHealth[];
  attention: HealthAttention[];
}

function assertString(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
}

function parseTable(value: unknown): StoreTableHealth {
  const table = record(value, "Store table health");
  exactKeys(table, ["table", "state", "reason"], "Store table health");
  assertNonEmptyString(table.table, "Store table health table");
  assertClosedValue(table.state, ["repaired", "degraded"] as const, "Store table health state");
  assertString(table.reason, "Store table health reason");
  return { table: table.table, state: table.state, reason: table.reason };
}

function parseStorage(value: unknown): StorageHealth {
  const storage = record(value, "Storage health");
  const keys = ["budgetBytes", "ownBytes", "cacheBytes", "pendingBytes", "full"];
  exactKeys(storage, keys, "Storage health");
  assertSafeCount(storage.budgetBytes, "Storage health budgetBytes");
  assertSafeCount(storage.ownBytes, "Storage health ownBytes");
  assertSafeCount(storage.cacheBytes, "Storage health cacheBytes");
  assertSafeCount(storage.pendingBytes, "Storage health pendingBytes");
  assertBoolean(storage.full, "Storage health full");
  return {
    budgetBytes: storage.budgetBytes,
    ownBytes: storage.ownBytes,
    cacheBytes: storage.cacheBytes,
    pendingBytes: storage.pendingBytes,
    full: storage.full,
  };
}

function parseStore(value: unknown): StoreHealth | null {
  if (value === null) return null;
  const store = record(value, "Store health");
  exactKeys(store, ["tables", "deferredAuditsDone", "storage"], "Store health");
  assertBoolean(store.deferredAuditsDone, "Store health deferredAuditsDone");
  return {
    tables: array(store.tables, "Store health tables").map(parseTable),
    deferredAuditsDone: store.deferredAuditsDone,
    storage: parseStorage(store.storage),
  };
}

function parseSubsystem(value: unknown): SubsystemHealth {
  const subsystem = record(value, "Subsystem health");
  exactKeys(subsystem, ["subsystem", "error", "retrying"], "Subsystem health");
  assertNonEmptyString(subsystem.subsystem, "Subsystem health subsystem");
  assertString(subsystem.error, "Subsystem health error");
  assertBoolean(subsystem.retrying, "Subsystem health retrying");
  return {
    subsystem: subsystem.subsystem,
    error: subsystem.error,
    retrying: subsystem.retrying,
  };
}

export function parseAppHealth(value: unknown): AppHealth {
  const health = record(value, "App health");
  exactKeys(health, ["store", "subsystems", "attention"], "App health");
  return {
    store: parseStore(health.store),
    subsystems: array(health.subsystems, "App health subsystems").map(parseSubsystem),
    attention: array(health.attention, "App health attention").map((item) => {
      assertClosedValue(item, HEALTH_ATTENTION, "App health attention");
      return item;
    }),
  };
}

/** The app's health now; answers at any time and changes nothing. */
export async function getAppHealth(): Promise<AppHealth> {
  return invoke<unknown>("get_app_health").then(parseAppHealth);
}
