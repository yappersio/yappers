import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertNonEmptyString, assertScopedId, exactKeys, parseScopedOperationResponse, record } from "./scopedValidation";

/** A Space's relays and whether this device trusts them in privacy mode (R7-4). */
export interface ScopedSpaceRelays {
  relays: string[];
  trusted: boolean;
}

export function parseScopedSpaceRelays(value: unknown): ScopedSpaceRelays {
  const response = record(value, "Space relays");
  exactKeys(response, ["relays", "trusted"], "Space relays");
  const relays = array(response.relays, "Space relays");
  if (relays.length > 3) throw new BridgeValidationError("Too many Space relays");
  assertBoolean(response.trusted, "Space relays");
  return {
    relays: relays.map((url) => { assertNonEmptyString(url, "Space relay"); return url; }),
    trusted: response.trusted,
  };
}

export async function scopedSpaceRelays(spaceId: string): Promise<ScopedSpaceRelays> {
  assertScopedId(spaceId, "spaceId");
  return parseScopedSpaceRelays(await invoke<unknown>("scoped_space_relays", { spaceId }));
}

export async function scopedSetSpaceRelays(spaceId: string, relays: readonly string[]): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  parseScopedOperationResponse(await invoke<unknown>("scoped_set_space_relays", { spaceId, relays }));
}

/** Trusts the Space's own relays in privacy mode, or no longer; a device-local choice. */
export async function scopedSetSpaceRelayTrust(spaceId: string, trusted: boolean): Promise<ScopedSpaceRelays> {
  assertScopedId(spaceId, "spaceId");
  const answer = parseScopedSpaceRelays(await invoke<unknown>("scoped_set_space_relay_trust", { spaceId, trusted }));
  if (answer.trusted !== trusted) throw new BridgeValidationError("Space relay trust disagrees");
  return answer;
}
