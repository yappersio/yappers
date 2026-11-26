import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { assertBoolean, exactKeys, record } from "./scopedValidation";

/** This account's delivery and read receipt choice, stored where the mailbox enforces it. */
export interface ReceiptSettings {
  readReceipts: boolean;
}

export function parseReceiptSettings(value: unknown): ReceiptSettings {
  const context = "Receipt settings response";
  const settings = record(value, context);
  exactKeys(settings, ["readReceipts"], context);
  assertBoolean(settings.readReceipts, `${context} readReceipts`);
  return { readReceipts: settings.readReceipts };
}

export async function getReceiptSettings(): Promise<ReceiptSettings> {
  return invoke<unknown>("get_receipt_settings").then(parseReceiptSettings);
}

/** Persists the choice; owed receipt work rechecks it before every send. */
export async function setReceiptSettings(readReceipts: boolean): Promise<ReceiptSettings> {
  assertBoolean(readReceipts, "readReceipts");
  const value = await invoke<unknown>("set_receipt_settings", { readReceipts });
  const settings = parseReceiptSettings(value);
  if (settings.readReceipts !== readReceipts) {
    throw new BridgeValidationError("Receipt settings disagree");
  }
  return settings;
}
