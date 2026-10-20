import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import { array, assertNonEmptyString, assertScopedId, exactKeys, parseScopedOperationResponse, record } from "./scopedValidation";

export async function scopedSpaceRelays(spaceId: string): Promise<string[]> {
  assertScopedId(spaceId, "spaceId");
  const response = record(await invoke<unknown>("scoped_space_relays", { spaceId }), "Space relays");
  exactKeys(response, ["relays"], "Space relays");
  const relays = array(response.relays, "Space relays");
  if (relays.length > 3) throw new BridgeValidationError("Too many Space relays");
  return relays.map((url) => { assertNonEmptyString(url, "Space relay"); return url; });
}

export async function scopedSetSpaceRelays(spaceId: string, relays: readonly string[]): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  parseScopedOperationResponse(await invoke<unknown>("scoped_set_space_relays", { spaceId, relays }));
}
