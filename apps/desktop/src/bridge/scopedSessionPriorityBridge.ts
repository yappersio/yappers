import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import type { NotificationPriorityRequest } from "../app/notifications/notificationPriorityOwner";
import { MAX_CHOSEN_LEVELS } from "../app/notifications/notificationLevels";
import { MAX_MUTED_CHANNELS, MAX_MUTED_SPACES } from "../app/notifications/notificationPreferences";
import { nativeSessionKey, parseNativeSessionBinding } from "./sessionBinding";
import { array, assertBoolean, assertClosedValue, assertScopedId, exactKeys, record } from "./scopedValidation";

function nonzeroId(value: unknown, name: string): asserts value is string {
  assertScopedId(value, name);
  if (value === "0".repeat(64)) throw new BridgeValidationError(`${name} is zero`);
}
function bounded(values: unknown, maximum: number, name: string): unknown[] {
  const entries = array(values, name);
  if (entries.length > maximum) throw new BridgeValidationError(`${name} exceeds its bound`);
  return entries;
}
function unique(seen: Set<string>, key: string, name: string) {
  if (seen.has(key)) throw new BridgeValidationError(`${name} is duplicated`);
  seen.add(key);
}

/** Validate the complete local request before invoking. Backend validates union capacity atomically. */
export function validateNotificationPriorityRequest(input: NotificationPriorityRequest): void {
  const request = record(input, "Session priorities request");
  exactKeys(request, ["binding", "update"], "Session priorities request");
  parseNativeSessionBinding(request.binding);
  const update = record(request.update, "Session priority update");
  exactKeys(update, ["kind", "choices", "mutedSpaces", "mutedChannels"], "Session priority update");
  assertClosedValue(update.kind, ["snapshot", "delta"], "Priority update kind");
  const delta = update.kind === "delta";
  const choices = new Set<string>();
  for (const value of bounded(update.choices, MAX_CHOSEN_LEVELS, "Priority choices")) {
    const choice = record(value, "Priority choice");
    exactKeys(choice, ["spaceId", "level"], "Priority choice");
    nonzeroId(choice.spaceId, "Priority Space");
    unique(choices, choice.spaceId, "Priority choice");
    if (!delta || choice.level !== null) assertClosedValue(choice.level, ["all", "mentions"], "Explicit priority level");
  }
  const spaces = new Set<string>();
  for (const value of bounded(update.mutedSpaces, MAX_MUTED_SPACES, "Priority Space mutes")) {
    if (delta) {
      const item = record(value, "Priority Space mute");
      exactKeys(item, ["spaceId", "muted"], "Priority Space mute");
      nonzeroId(item.spaceId, "Muted Space");
      assertBoolean(item.muted, "Space muted");
      unique(spaces, item.spaceId, "Space mute");
    } else {
      nonzeroId(value, "Muted Space");
      unique(spaces, value, "Space mute");
    }
  }
  const channels = new Set<string>();
  for (const value of bounded(update.mutedChannels, MAX_MUTED_CHANNELS, "Priority channel mutes")) {
    const item = record(value, "Priority channel mute");
    exactKeys(item, delta ? ["spaceId", "channelId", "muted"] : ["spaceId", "channelId"], "Priority channel mute");
    nonzeroId(item.spaceId, "Channel mute Space");
    nonzeroId(item.channelId, "Muted channel");
    if (delta) assertBoolean(item.muted, "Channel muted");
    unique(channels, `${item.spaceId}/${item.channelId}`, "Channel mute");
  }
}

/** Unlinked until native registration and the B2 app API are committed. */
export async function scopedUpdateSessionPriorities(request: NotificationPriorityRequest): Promise<void> {
  validateNotificationPriorityRequest(request);
  const response = record(await invoke<unknown>("scoped_update_session_priorities", { request }), "Session priority response");
  exactKeys(response, ["binding"], "Session priority response");
  const binding = parseNativeSessionBinding(response.binding);
  if (nativeSessionKey(binding) !== nativeSessionKey(request.binding)) throw new BridgeValidationError("Session priority owner changed");
}
