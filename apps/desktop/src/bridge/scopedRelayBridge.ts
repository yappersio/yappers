import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import {
  array, assertBoolean, assertClosedValue, assertNonEmptyString, assertSafeCount, assertScopedId,
  exactKeys, parseScopedOperationResponse, record,
} from "./scopedValidation";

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

/** The live states a relay this device uses can show (#197). */
export const SCOPED_SPACE_RELAY_CONNECTIONS = ["connected", "connecting", "unreachable"] as const;

export type ScopedSpaceRelayConnection = (typeof SCOPED_SPACE_RELAY_CONNECTIONS)[number];

/**
 * One of a Space's pinned relays as this device knows it: `trusted` means this device uses
 * the relay, so `connection` (and `latencyMs`, when known) are set; an untrusted relay carries
 * its address alone.
 */
export interface ScopedSpaceRelayStatus {
  url: string;
  trusted: boolean;
  connection: ScopedSpaceRelayConnection | null;
  latencyMs: number | null;
}

export function parseScopedSpaceRelayStatus(value: unknown): ScopedSpaceRelayStatus[] {
  const context = "Space relay status";
  const response = record(value, context);
  exactKeys(response, ["relays"], context);
  const relays = array(response.relays, context);
  if (relays.length > 3) throw new BridgeValidationError("Too many Space relays");
  return relays.map((entry) => {
    const row = record(entry, `${context} row`);
    const url = row.url;
    const trusted = row.trusted;
    assertNonEmptyString(url, `${context} url`);
    assertBoolean(trusted, `${context} trusted`);
    if (!trusted) {
      exactKeys(row, ["url", "trusted"], `${context} row`);
      return { url, trusted: false, connection: null, latencyMs: null };
    }
    const hasLatency = Object.prototype.hasOwnProperty.call(row, "latencyMs");
    exactKeys(row, hasLatency ? ["url", "trusted", "connection", "latencyMs"] : ["url", "trusted", "connection"], `${context} row`);
    const connection = row.connection;
    assertClosedValue(connection, SCOPED_SPACE_RELAY_CONNECTIONS, `${context} connection`);
    if (!hasLatency) return { url, trusted: true, connection, latencyMs: null };
    const latencyMs = row.latencyMs;
    assertSafeCount(latencyMs, `${context} latencyMs`);
    return { url, trusted: true, connection, latencyMs };
  });
}

/** The Space's pinned relays with the live state this device already knows; no relay is dialed. */
export async function scopedSpaceRelayStatus(spaceId: string): Promise<ScopedSpaceRelayStatus[]> {
  assertScopedId(spaceId, "spaceId");
  return parseScopedSpaceRelayStatus(await invoke<unknown>("scoped_space_relay_status", { spaceId }));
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
