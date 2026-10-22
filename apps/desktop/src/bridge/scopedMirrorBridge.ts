import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { parseNativeSessionBinding, type NativeSessionBinding } from "./sessionBinding";
import { array, assertBoolean, assertSafeCount, assertScopedId, exactKeys, record } from "./scopedValidation";

/** What this device keeps for one mirrored Space. */
export interface MirrorSpaceStatus { heldBytes: number; pausedForDisk: boolean }
export interface MirrorSpacesSnapshot {
  binding: NativeSessionBinding; spaceIds: string[]; saved: boolean;
  status: ReadonlyMap<string, MirrorSpaceStatus>;
  /** How many times a nearly full disk paused mirror fetching since the app started. */
  diskPauses: number;
}
function parseStatus(value: unknown): ReadonlyMap<string, MirrorSpaceStatus> {
  const rows = array(value, "Mirror status");
  if (rows.length > 256) throw new BridgeValidationError("Mirror status exceeds its bound");
  const status = new Map<string, MirrorSpaceStatus>();
  for (const row of rows) {
    const data = record(row, "Mirror Space status");
    exactKeys(data, ["spaceId", "heldBytes", "pausedForDisk"], "Mirror Space status");
    assertScopedId(data.spaceId, "Mirror status Space");
    if (status.has(data.spaceId)) throw new BridgeValidationError("Mirror status Space is repeated");
    assertSafeCount(data.heldBytes, "Mirror held bytes");
    assertBoolean(data.pausedForDisk, "Mirror paused for disk");
    status.set(data.spaceId, { heldBytes: data.heldBytes, pausedForDisk: data.pausedForDisk });
  }
  return status;
}
function parse(value: unknown): MirrorSpacesSnapshot {
  const data = record(value, "Mirror spaces");
  exactKeys(data, ["binding", "spaceIds", "saved", "status", "diskPauses"], "Mirror spaces");
  const binding = parseNativeSessionBinding(data.binding);
  assertBoolean(data.saved, "Mirror preferences saved");
  const ids = array(data.spaceIds, "Mirrored spaces");
  if (ids.length > 256) throw new BridgeValidationError("Mirrored spaces exceed their bound");
  const seen = new Set<string>();
  const spaceIds = ids.map(id => {
    assertScopedId(id, "Mirrored Space");
    if (id === "0".repeat(64) || seen.has(id)) throw new BridgeValidationError("Mirrored Space is invalid");
    seen.add(id); return id;
  });
  assertSafeCount(data.diskPauses, "Mirror disk pauses");
  return { binding, spaceIds, saved: data.saved, status: parseStatus(data.status), diskPauses: data.diskPauses };
}
export async function readMirrorSpaces(): Promise<MirrorSpacesSnapshot> {
  return parse(await invoke("scoped_mirror_spaces"));
}
export async function writeMirrorSpace(binding: NativeSessionBinding, spaceId: string, enabled: boolean): Promise<MirrorSpacesSnapshot> {
  parseNativeSessionBinding(binding); assertScopedId(spaceId, "Mirror Space");
  if (spaceId === "0".repeat(64)) throw new BridgeValidationError("Mirror Space is invalid");
  assertBoolean(enabled, "Mirror enabled");
  return parse(await invoke("scoped_set_mirror_space", { request: { binding, spaceId, enabled } }));
}
