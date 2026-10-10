import { invoke } from "@tauri-apps/api/core";
import {isIosRuntime} from "../shared/platform/iosRuntime";

export type StartupStoreNotice = {
  kind: "legacy_linux_store";
  chosenPath: string;
  legacyPath: string;
} | {kind: "ios_backup_exclusion_failed"};

/** Optional startup IPC; unknown future notices never hold startup or grant authority. */
export function parseStartupStoreNotice(value: unknown): StartupStoreNotice | null {
  if (value === null) return null;
  if (typeof value !== "object" || Array.isArray(value)) throw new Error("invalid startup notice");
  const record = value as Record<string, unknown>;
  if (isIosRuntime() && record.kind === "ios_backup_exclusion_failed") return {kind: "ios_backup_exclusion_failed"};
  if (record.kind !== "legacy_linux_store") return null;
  return {kind: "legacy_linux_store", chosenPath: noticePath(record.chosenPath), legacyPath: noticePath(record.legacyPath)};
}

function noticePath(value: unknown): string {
  if (typeof value !== "string" || value.length === 0 || value.length > 65_536 || value.includes("\0")) throw new Error("invalid startup notice path");
  return value;
}

export async function getStartupStoreNotice(): Promise<StartupStoreNotice | null> {
  return parseStartupStoreNotice(await invoke<unknown>("get_startup_store_notice"));
}

export async function acknowledgeStartupStoreNotice(kind: StartupStoreNotice["kind"]): Promise<boolean> {
  const result = await invoke<unknown>("acknowledge_startup_store_notice", {kind});
  if (typeof result !== "boolean") throw new Error("invalid startup notice acknowledgement");
  return result;
}
