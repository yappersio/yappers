import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";

/** null means this platform has no Windows startup setting. */
export async function getStartWithWindows(): Promise<boolean | null> {
  const value = await invoke<unknown>("get_start_with_windows");
  if (value === null || typeof value === "boolean") return value;
  throw new BridgeValidationError("Invalid Windows startup response");
}

export async function setStartWithWindows(enabled: boolean): Promise<boolean> {
  const value = await invoke<unknown>("set_start_with_windows", { enabled });
  if (typeof value === "boolean") return value;
  throw new BridgeValidationError("Invalid Windows startup response");
}
