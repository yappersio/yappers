// The lock screen's backdrop choice (#155): the look's art, plain black, or the look's flat canvas
// colour. It is kept in the open account's storage (bound before the lock shows); nothing about it
// travels.

import { accountStorage } from "../../shared/storage/scopedStorage";

export type LockBackground = "art" | "black" | "colour";

const STORAGE_KEY = "hub.lock.background";
const VALUES: readonly LockBackground[] = ["art", "black", "colour"];

type Store = Pick<Storage, "getItem" | "setItem">;

/** The chosen backdrop, or the look's art when this device has none. */
export function readLockBackground(store: Store | null = accountStorage): LockBackground {
  try {
    const value = store?.getItem(STORAGE_KEY);
    return VALUES.find((candidate) => candidate === value) ?? "art";
  } catch {
    return "art";
  }
}

/** The next backdrop in the picker's order. */
export function nextLockBackground(current: LockBackground): LockBackground {
  const index = VALUES.indexOf(current);
  return VALUES[(index + 1) % VALUES.length]!;
}

/** Remembers the backdrop on this device. */
export function writeLockBackground(value: LockBackground, store: Store | null = accountStorage): void {
  try {
    store?.setItem(STORAGE_KEY, value);
  } catch {
    // A device whose storage is full or blocked still shows the choice this session.
  }
}
