import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { parseNativeSessionBinding, type NativeSessionBinding } from "./sessionBinding";
import { array, assertBoolean, assertScopedId, exactKeys, record } from "./scopedValidation";

/** The Spaces this device chose to wake while they are asleep. */
export interface SpaceWakersSnapshot {
  binding: NativeSessionBinding;
  spaceIds: string[];
  saved: boolean;
}

function parse(value: unknown): SpaceWakersSnapshot {
  const data = record(value, "Space wake choices");
  exactKeys(data, ["binding", "spaceIds", "saved"], "Space wake choices");
  const binding = parseNativeSessionBinding(data.binding);
  assertBoolean(data.saved, "Space wake choices saved");
  const ids = array(data.spaceIds, "Space wake Spaces");
  if (ids.length > 256) throw new BridgeValidationError("Space wake Spaces exceed their bound");
  const seen = new Set<string>();
  const spaceIds = ids.map(id => {
    assertScopedId(id, "Space wake Space");
    if (id === "0".repeat(64) || seen.has(id)) throw new BridgeValidationError("Space wake Space is invalid");
    seen.add(id);
    return id;
  });
  return { binding, spaceIds, saved: data.saved };
}

export async function readSpaceWakers(): Promise<SpaceWakersSnapshot> {
  return parse(await invoke("scoped_space_wake_wakers"));
}

/** Turns this device's waker choice for one Space on or off. */
export async function writeSpaceWaker(binding: NativeSessionBinding, spaceId: string, enabled: boolean): Promise<SpaceWakersSnapshot> {
  parseNativeSessionBinding(binding);
  assertScopedId(spaceId, "Space wake Space");
  if (spaceId === "0".repeat(64)) throw new BridgeValidationError("Space wake Space is invalid");
  assertBoolean(enabled, "Space wake enabled");
  return parse(await invoke("scoped_set_space_wake_waker", { request: { binding, spaceId, enabled } }));
}
