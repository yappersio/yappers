// Owner-approved activity status (2026-11-30): this device's local detection
// settings and live preview. The detection and matching run in Rust
// (`src-tauri/src/state/activity_status.rs`); the raw process list never
// reaches this side. Every answer is parsed strictly before the UI sees it.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";
import { parsePresenceActivity, type PresenceActivity } from "../shared/presence/presenceActivity";

export const ACTIVITY_SHARE_WITH = ["everyone", "friends", "spaces"] as const;
export type ActivityShareWith = (typeof ACTIVITY_SHARE_WITH)[number];
export const ACTIVITY_ENTRY_KINDS = ["playing", "using"] as const;
export type ActivityEntryKind = (typeof ACTIVITY_ENTRY_KINDS)[number];

export const MAX_ACTIVITY_HIDDEN_APPS = 256;
export const MAX_ACTIVITY_CUSTOM_APPS = 64;
export const MAX_ACTIVITY_SPACES = 256;
export const MAX_ACTIVITY_CUSTOM_NAME_BYTES = 64;
export const MAX_ACTIVITY_CUSTOM_MATCH_BYTES = 128;

export interface CustomActivity {
  name: string;
  kind: ActivityEntryKind;
  executable: string;
}

export interface ActivitySettings {
  enabled: boolean;
  shareWith: ActivityShareWith;
  spaceIds: string[];
  hiddenApps: string[];
  shareMusic: boolean;
  customApps: CustomActivity[];
}

export interface ActivityStatusView {
  enabled: boolean;
  activity?: PresenceActivity;
  checkedAtMs: number | null;
}

export interface ActivityCatalogEntry {
  key: string;
  name: string;
  kind: ActivityEntryKind;
}

/** The hide-list key of a custom entry, matching the Rust matcher's normalization. */
export function customActivityKey(executable: string): string {
  let base = executable.trim().split(/[\\/]/u).pop() ?? "";
  base = base.toLowerCase().replace(/\.exe$/u, "").replace(/\.app$/u, "").trim();
  return `custom:${base}`;
}

function stringList(value: unknown, field: string, limit: number, maxBytes: number): string[] {
  const list = array(value, field);
  if (list.length > limit) throw new BridgeValidationError(`${field} is too long`);
  return list.map((entry) => {
    assertNonEmptyString(entry, `${field} entry`);
    if (entry.length > maxBytes) throw new BridgeValidationError(`${field} entry is too long`);
    return entry;
  });
}

export function parseActivitySettings(value: unknown): ActivitySettings {
  const context = "Activity settings response";
  const settings = record(value, context);
  exactKeys(
    settings,
    ["enabled", "shareWith", "spaceIds", "hiddenApps", "shareMusic", "customApps"],
    context,
  );
  assertBoolean(settings.enabled, `${context} enabled`);
  assertClosedValue(settings.shareWith, ACTIVITY_SHARE_WITH, `${context} shareWith`);
  assertBoolean(settings.shareMusic, `${context} shareMusic`);
  const spaceIds = stringList(settings.spaceIds, `${context} spaceIds`, MAX_ACTIVITY_SPACES, 64);
  const hiddenApps = stringList(
    settings.hiddenApps,
    `${context} hiddenApps`,
    MAX_ACTIVITY_HIDDEN_APPS,
    MAX_ACTIVITY_CUSTOM_MATCH_BYTES,
  );
  const customApps = array(settings.customApps, `${context} customApps`);
  if (customApps.length > MAX_ACTIVITY_CUSTOM_APPS) {
    throw new BridgeValidationError(`${context} customApps is too long`);
  }
  return {
    enabled: settings.enabled,
    shareWith: settings.shareWith,
    spaceIds,
    hiddenApps,
    shareMusic: settings.shareMusic,
    customApps: customApps.map((entry) => {
      const custom = record(entry, `${context} custom app`);
      exactKeys(custom, ["name", "kind", "executable"], `${context} custom app`);
      assertNonEmptyString(custom.name, `${context} custom name`);
      assertNonEmptyString(custom.executable, `${context} custom executable`);
      if (custom.name.length > MAX_ACTIVITY_CUSTOM_NAME_BYTES ||
          custom.executable.length > MAX_ACTIVITY_CUSTOM_MATCH_BYTES) {
        throw new BridgeValidationError(`${context} custom app is too long`);
      }
      assertClosedValue(custom.kind, ACTIVITY_ENTRY_KINDS, `${context} custom kind`);
      return { name: custom.name, kind: custom.kind, executable: custom.executable };
    }),
  };
}

export function parseActivityStatus(value: unknown): ActivityStatusView {
  const context = "Activity status response";
  const status = record(value, context);
  const hasActivity = Object.prototype.hasOwnProperty.call(status, "activity");
  exactKeys(status, ["enabled", "checkedAtMs", ...(hasActivity ? ["activity"] : [])], context);
  assertBoolean(status.enabled, `${context} enabled`);
  if (status.checkedAtMs !== null) assertSafeCount(status.checkedAtMs, `${context} checkedAtMs`);
  return {
    enabled: status.enabled,
    checkedAtMs: status.checkedAtMs,
    ...(hasActivity && status.activity !== null
      ? { activity: parsePresenceActivity(status.activity, `${context} activity`) }
      : {}),
  };
}

function parseActivityCatalog(value: unknown): ActivityCatalogEntry[] {
  const context = "Activity catalog response";
  const entries = array(value, context);
  return entries.map((entry) => {
    const row = record(entry, `${context} entry`);
    exactKeys(row, ["key", "name", "kind"], `${context} entry`);
    assertNonEmptyString(row.key, `${context} key`);
    assertNonEmptyString(row.name, `${context} name`);
    assertClosedValue(row.kind, ACTIVITY_ENTRY_KINDS, `${context} kind`);
    return { key: row.key, name: row.name, kind: row.kind };
  });
}

export async function getActivitySettings(): Promise<ActivitySettings> {
  return parseActivitySettings(await invoke("get_activity_settings"));
}

export async function setActivitySettings(settings: ActivitySettings): Promise<ActivitySettings> {
  return parseActivitySettings(await invoke("set_activity_settings", { settings }));
}

export async function getActivityStatus(): Promise<ActivityStatusView> {
  return parseActivityStatus(await invoke("activity_status"));
}

export async function activityStatusTick(): Promise<ActivityStatusView> {
  return parseActivityStatus(await invoke("activity_status_tick"));
}

export async function activityStatusStop(): Promise<void> {
  await invoke("activity_status_stop");
}

export async function getActivityCatalog(): Promise<ActivityCatalogEntry[]> {
  return parseActivityCatalog(await invoke("activity_catalog"));
}

/** The command error code a failed activity call carried. */
export function isActivityUnavailable(error: unknown): boolean {
  return error !== null && typeof error === "object" &&
    "code" in error && (error as { code?: unknown }).code === "activity_status_unavailable";
}
