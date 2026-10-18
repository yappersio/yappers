import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { BridgeValidationError } from "./commandErrors";
import { assertBoolean, assertClosedValue, assertSafeCount, exactKeys, record } from "./scopedValidation";

export interface PushSettings {
  enabled: boolean;
  explicit: boolean | null;
  defaultReason: "privacy" | "desktop" | "none";
  state: "off" | "pending" | "registered" | "unsupported" | "failed";
  reason: "no native push" | "permission" | "no gateway" | "mailbox has no push" | null;
  attempts: number | null;
  revision: number;
}

export const effectivePushSetting = (choice: boolean | null, mobile: boolean, privacy: boolean) =>
  mobile && (choice ?? !privacy);

export function parsePushSettings(value: unknown): PushSettings {
  const item = record(value, "Push settings");
  exactKeys(item, ["enabled", "explicit", "defaultReason", "state", "reason", "attempts", "revision"], "Push settings");
  assertBoolean(item.enabled, "Push enabled");
  if (item.explicit !== null) assertBoolean(item.explicit, "Explicit push choice");
  assertClosedValue(item.defaultReason, ["privacy", "desktop", "none"] as const, "Push default");
  assertClosedValue(item.state, ["off", "pending", "registered", "unsupported", "failed"] as const, "Push state");
  if (item.reason !== null) assertClosedValue(item.reason, ["no native push", "permission", "no gateway", "mailbox has no push"] as const, "Push unsupported reason");
  assertSafeCount(item.revision, "Push revision");
  if (item.attempts !== null) assertSafeCount(item.attempts, "Push attempts", 8);
  if ((item.state === "unsupported") !== (item.reason !== null) ||
      (item.state === "failed" ? item.attempts === null || item.attempts === 0 : item.attempts !== null) ||
      (item.state === "registered" && !item.enabled) || (item.state === "off" && item.enabled) ||
      item.enabled !== effectivePushSetting(item.explicit, item.defaultReason !== "desktop", item.defaultReason === "privacy")) {
    throw new BridgeValidationError("Inconsistent push settings");
  }
  return { enabled: item.enabled, explicit: item.explicit, defaultReason: item.defaultReason,
    state: item.state, reason: item.reason, attempts: item.attempts, revision: item.revision };
}

export const getPushSettings = () => invoke<unknown>("push_settings_get").then(parsePushSettings);
export function setPushSettings(enabled: boolean): Promise<PushSettings> {
  assertBoolean(enabled, "Push choice");
  return invoke<unknown>("push_settings_set", { enabled }).then(value => {
    const settings = parsePushSettings(value);
    if (settings.explicit !== enabled) throw new BridgeValidationError("Push reply names another choice");
    return settings;
  });
}
export const listenForPushSettings = (changed: (value: PushSettings) => void) =>
  listen<unknown>("push-settings-changed", event => changed(parsePushSettings(event.payload)));
