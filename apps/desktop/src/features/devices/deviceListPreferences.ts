// The device list's own local preferences, remembered per account in the account-scoped
// browser storage (`shared/storage/scopedStorage`, the same mechanism the other settings
// toggles use): whether "Your devices" hides removed/revoked devices. Default: hidden.

import { useSyncExternalStore } from "react";

import { accountStorage } from "../../shared/storage/scopedStorage";

export interface DeviceListPreferenceStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

const cache = new Map<string, boolean>();
const listeners = new Set<() => void>();

export function hideRemovedDevicesKey(accountId: string): string {
  return `hub.devices.hide-removed.v1:${accountId}`;
}

/** Stored as "on"/"off"; anything else (or no entry) starts with removed devices hidden. */
export function parseHideRemovedDevices(value: string | null): boolean {
  return value !== "off";
}

export function readHideRemovedDevices(
  accountId: string,
  storage: DeviceListPreferenceStorage = accountStorage,
): boolean {
  const held = cache.get(accountId);
  if (held !== undefined) return held;
  let value = true;
  try {
    value = parseHideRemovedDevices(storage.getItem(hideRemovedDevicesKey(accountId)));
  } catch {
    // Unavailable storage starts with the default.
  }
  cache.set(accountId, value);
  return value;
}

export function setHideRemovedDevices(
  accountId: string,
  hide: boolean,
  storage: DeviceListPreferenceStorage = accountStorage,
): void {
  cache.set(accountId, hide);
  try {
    storage.setItem(hideRemovedDevicesKey(accountId), hide ? "on" : "off");
  } catch {
    // This session still keeps the explicit choice.
  }
  for (const listener of listeners) listener();
}

export function subscribeHideRemovedDevices(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useHideRemovedDevices(accountId: string): boolean {
  return useSyncExternalStore(
    subscribeHideRemovedDevices,
    () => readHideRemovedDevices(accountId),
    () => readHideRemovedDevices(accountId),
  );
}
