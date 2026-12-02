import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { array, assertBoolean, assertClosedValue, assertSafeCount, assertScopedId, exactKeys, record, U32_MAX } from "./scopedValidation";
import type { SessionIdentity } from "../state/session/currentSession";
import type { PersonPresence } from "../shared/presence/personPresence";
import { parsePresenceActivity } from "../shared/presence/presenceActivity";
export interface ContactPresenceSnapshot extends SessionIdentity {
  capturedAtMs: number;
  partial: boolean;
  /** When the soonest online shown only from a friend's direct answer ends: read again then. */
  refreshAtMs: number | null;
  people: (PersonPresence & { accountId: string })[];
}
export function parseContactPresence(value: unknown, binding: SessionIdentity): ContactPresenceSnapshot {
  const source = record(value, "Contact presence");
  exactKeys(source, ["accountId", "localDeviceId", "localDeviceGeneration", "capturedAtMs", "partial", "refreshAtMs", "people"], "Contact presence");
  assertScopedId(source.accountId, "Presence account"); assertScopedId(source.localDeviceId, "Presence device");
  assertSafeCount(source.localDeviceGeneration, "Presence generation", U32_MAX);
  if (source.accountId !== binding.accountId || source.localDeviceId !== binding.localDeviceId ||
      source.localDeviceGeneration !== binding.localDeviceGeneration || source.localDeviceGeneration === 0) throw new BridgeValidationError("Presence reader changed");
  assertSafeCount(source.capturedAtMs, "Presence capture"); assertBoolean(source.partial, "Presence partial");
  if (source.refreshAtMs !== null) assertSafeCount(source.refreshAtMs, "Presence refresh");
  const people = array(source.people, "Presence people").map(value => {
    const row = record(value, "Person presence");
    const hasActivity = Object.prototype.hasOwnProperty.call(row, "activity");
    exactKeys(row, ["accountId", "state", "hidden", "lastSeenMs", ...(hasActivity ? ["activity"] : [])], "Person presence");
    assertScopedId(row.accountId, "Presence peer"); assertClosedValue(row.state, ["online", "offline", "unknown"] as const, "Presence state");
    assertBoolean(row.hidden, "Presence hidden");
    if (row.lastSeenMs !== null) assertSafeCount(row.lastSeenMs, "Presence last seen");
    if ((row.hidden || row.state !== "offline") && row.lastSeenMs !== null || row.hidden && row.state === "online") {
      throw new BridgeValidationError("Invalid privacy-aware presence");
    }
    const activity = hasActivity && row.activity !== null
      ? parsePresenceActivity(row.activity, "Person presence activity")
      : null;
    if (activity !== null && (row.state !== "online" || row.hidden)) {
      throw new BridgeValidationError("Invalid privacy-aware presence activity");
    }
    return { accountId: row.accountId, state: row.state, hidden: row.hidden, lastSeenMs: row.lastSeenMs, activity };
  });
  if (people.length > 1024 || new Set(people.map(row => row.accountId)).size !== people.length ||
      people.some(row => row.accountId === binding.accountId) || source.partial && people.some(row => row.state === "online") ||
      source.refreshAtMs !== null && (source.refreshAtMs <= source.capturedAtMs || !people.some(row => row.state === "online"))) {
    throw new BridgeValidationError("Invalid presence inventory");
  }
  return { accountId: source.accountId, localDeviceId: source.localDeviceId, localDeviceGeneration: source.localDeviceGeneration,
    capturedAtMs: source.capturedAtMs, partial: source.partial, refreshAtMs: source.refreshAtMs, people };
}
export async function getContactPresence(binding: SessionIdentity): Promise<ContactPresenceSnapshot> {
  return parseContactPresence(await invoke("contact_presence"), binding);
}
