import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import {isIosRuntime} from "../shared/platform/iosRuntime";

export type StartupStoreNotice = {kind: "ios_backup_exclusion_failed"};

/** Optional startup IPC; unknown future notices never hold startup or grant authority. */
export function parseStartupStoreNotice(value: unknown): StartupStoreNotice | null {
  if (value === null) return null;
  if (typeof value !== "object" || Array.isArray(value)) throw new BridgeValidationError("invalid startup notice");
  const record = value as Record<string, unknown>;
  if (isIosRuntime() && record.kind === "ios_backup_exclusion_failed") return {kind: "ios_backup_exclusion_failed"};
  return null;
}

export async function getStartupStoreNotice(): Promise<StartupStoreNotice | null> {
  return parseStartupStoreNotice(await invoke<unknown>("get_startup_store_notice"));
}

export async function acknowledgeStartupStoreNotice(kind: StartupStoreNotice["kind"]): Promise<boolean> {
  const result = await invoke<unknown>("acknowledge_startup_store_notice", {kind});
  if (typeof result !== "boolean") throw new BridgeValidationError("invalid startup notice acknowledgement");
  return result;
}
