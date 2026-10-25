import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import { array, assertClosedValue, assertNonEmptyString, assertScopedId, exactKeys, parseScopedOperationResponse, record } from "./scopedValidation";

/**
 * R7-4: how this device trusts a Space's relays in privacy mode. `changed`: trusted once,
 * but the Space pins a relay the user has not trusted since, which privacy mode leaves unused.
 */
export type ScopedSpaceRelayTrust = "off" | "trusted" | "changed";

/** A Space's relays and how this device trusts them in privacy mode. */
export interface ScopedSpaceRelays {
  relays: string[];
  trust: ScopedSpaceRelayTrust;
}

export function parseScopedSpaceRelays(value: unknown): ScopedSpaceRelays {
  const response = record(value, "Space relays");
  exactKeys(response, ["relays", "trust"], "Space relays");
  const relays = array(response.relays, "Space relays");
  if (relays.length > 3) throw new BridgeValidationError("Too many Space relays");
  assertClosedValue(response.trust, ["off", "trusted", "changed"] as const, "Space relays");
  return {
    relays: relays.map((url) => { assertNonEmptyString(url, "Space relay"); return url; }),
    trust: response.trust,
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

/**
 * Trusts the Space's relays the user saw (`relays`, as `scopedSpaceRelays` answered them) in
 * privacy mode, or no longer; a device-local choice. Refused with `scoped_action_changed`
 * once the Space pins other relays.
 */
export async function scopedSetSpaceRelayTrust(
  spaceId: string, relays: readonly string[], trusted: boolean,
): Promise<ScopedSpaceRelays> {
  assertScopedId(spaceId, "spaceId");
  const answer = parseScopedSpaceRelays(
    await invoke<unknown>("scoped_set_space_relay_trust", { spaceId, relays, trusted }),
  );
  if ((answer.trust === "trusted") !== trusted) throw new BridgeValidationError("Space relay trust disagrees");
  return answer;
}
