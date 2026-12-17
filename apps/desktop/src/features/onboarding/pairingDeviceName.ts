// The "Name this device" field while pairing: the machine's host name prefills it from native,
// and a changed, non-blank name is applied through the rename command after pairing succeeds.
// The draft and default live here (not in a component's state) because the pairing card unmounts
// the moment the account becomes ready.
import {
  localDeviceDefaultName,
  renameLocalDevice,
  type AppSnapshot,
} from "../../bridge/backend";

/** Same bound as the server's device-name limit (`DEVICE_LABEL_NAME_BYTES`). */
export const MAX_DEVICE_NAME_LENGTH = 64;

let defaultName: string | null = null;
let draft: string | null = null;
const listeners = new Set<() => void>();

function notifyPairingDeviceName(): void {
  for (const listener of [...listeners]) listener();
}

/** Subscribes the mounted field to the one displayed/submitted draft. */
export function subscribePairingDeviceName(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The value the field shows: what the person typed, else the default host name. */
export function pairingDeviceNameValue(): string {
  return draft ?? defaultName ?? "";
}

/** Remembers the machine's default name so the field is prefilled once it arrives. */
export function setPairingDefaultDeviceName(name: string): void {
  if (defaultName === name) return;
  defaultName = name;
  notifyPairingDeviceName();
}

/** Records the person's edit; `""` means they cleared the field (which keeps the default). */
export function setPairingDeviceNameDraft(value: string): void {
  if (draft === value) return;
  draft = value;
  notifyPairingDeviceName();
}

/** Clears only the edit; the default stays known for the next pairing screen. */
export function clearPairingDeviceName(): void {
  if (draft === null) return;
  draft = null;
  notifyPairingDeviceName();
}

/** Test seam: forget both the cached default and any draft. */
export function resetPairingDeviceName(): void {
  if (defaultName === null && draft === null) return;
  defaultName = null;
  draft = null;
  notifyPairingDeviceName();
}

/** Loads the machine's default name once; failures leave the field empty. */
export async function loadDefaultPairingDeviceName(): Promise<string> {
  if (defaultName !== null) return defaultName;
  const name = await localDeviceDefaultName();
  const resolved = typeof name === "string" ? name : "";
  if (defaultName !== resolved) {
    defaultName = resolved;
    notifyPairingDeviceName();
  }
  return defaultName;
}

/**
 * The trimmed name to rename to after pairing: `null` when the field is blank or still the
 * default, so the default declaration stands.
 */
export function chosenPairingDeviceName(): string | null {
  const fallback = (defaultName ?? "").trim();
  const value = (draft ?? defaultName ?? "").trim();
  if (value.length === 0 || value === fallback) return null;
  return value;
}

/**
 * Applies the pairing label after pairing succeeded. Returns the renamed snapshot, or `null`
 * when the default is kept (no rename call is made).
 */
export async function applyChosenPairingDeviceName(): Promise<AppSnapshot | null> {
  const name = chosenPairingDeviceName();
  clearPairingDeviceName();
  if (name === null) return null;
  return renameLocalDevice(name);
}
