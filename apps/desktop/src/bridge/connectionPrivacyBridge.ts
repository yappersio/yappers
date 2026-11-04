import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import { assertBoolean, assertClosedValue, exactKeys, record } from "./scopedValidation";

export type ConnectionPrivacy = "standard" | "private";
export interface ConnectionPrivacySettings {
  connectionPrivacy: ConnectionPrivacy;
  configured: boolean;
  readFailed: boolean;
  applies: boolean;
  linkPreviewsDefault: boolean;
}

export function parseConnectionPrivacy(value: unknown): ConnectionPrivacySettings {
  const data = record(value, "connection_privacy");
  exactKeys(data, ["connectionPrivacy", "configured", "applies", "linkPreviewsDefault", "readFailed"], "connection_privacy");
  assertClosedValue(data.connectionPrivacy, ["standard", "private"] as const, "connection_privacy");
  for (const key of ["configured", "applies", "linkPreviewsDefault", "readFailed"] as const) {
    assertBoolean(data[key], "connection_privacy");
  }
  if (data.linkPreviewsDefault !== (data.connectionPrivacy === "standard") ||
      (!data.configured && !data.readFailed && data.connectionPrivacy !== "standard") ||
      (data.readFailed && (data.configured || data.connectionPrivacy !== "private"))) {
    throw new BridgeValidationError("connection_privacy defaults disagree");
  }
  return data as unknown as ConnectionPrivacySettings;
}

export async function getConnectionPrivacy(): Promise<ConnectionPrivacySettings> {
  return parseConnectionPrivacy(await invoke("connection_privacy_get"));
}

export async function setConnectionPrivacy(choice: ConnectionPrivacy): Promise<ConnectionPrivacySettings> {
  const settings = parseConnectionPrivacy(await invoke("connection_privacy_set", { choice }));
  if (!settings.configured || settings.connectionPrivacy !== choice) {
    throw new BridgeValidationError("connection_privacy choice disagrees");
  }
  return settings;
}
