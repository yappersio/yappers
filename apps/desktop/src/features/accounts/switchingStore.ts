// The account switch the page is waiting on (#156): shown from the click that
// asks for it until the host reloads the page, and read back by the reloaded
// page so it never flashes an empty shell before its first snapshot. The one
// copy is a single step line; the status dialog owns the rest.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import {
  ACCOUNT_SWITCHING_KEY,
  deviceSessionStorage,
} from "../../shared/storage/scopedStorage";

export interface SwitchingTarget {
  /** The slot being opened; empty when the host announced a switch we did not start. */
  slot: string;
  /** The account's local label; empty when unknown. */
  label: string;
}

function readStored(): SwitchingTarget | null {
  try {
    const raw = deviceSessionStorage.getItem(ACCOUNT_SWITCHING_KEY);
    if (raw === null) return null;
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    if (typeof record.slot !== "string" || typeof record.label !== "string") return null;
    if (record.slot !== "" && !/^[0-9a-f]{16}$/.test(record.slot)) return null;
    if (record.label.length > 32) return null;
    return { slot: record.slot, label: record.label };
  } catch {
    return null;
  }
}

function writeStored(target: SwitchingTarget | null): void {
  try {
    if (target === null) deviceSessionStorage.removeItem(ACCOUNT_SWITCHING_KEY);
    else deviceSessionStorage.setItem(ACCOUNT_SWITCHING_KEY, JSON.stringify(target));
  } catch {
    // The switch itself goes on; only the reloaded page's first frame loses the notice.
  }
}

export const switchingStore = createStore<{ target: SwitchingTarget | null }>()(() => ({
  target: readStored(),
}));

/** Shows the switch to `slot`, named by `label`, until the reload. */
export function beginSwitching(slot: string, label: string): void {
  const target = { slot, label };
  writeStored(target);
  switchingStore.setState({ target });
}

/** A switch announced by the host without a label of ours (the app-level `accounts-phase`). */
export function beginHostSwitching(): void {
  if (switchingStore.getState().target !== null) return;
  beginSwitching("", "");
}

/** The reloaded page has its first snapshot, or the switch failed: the notice is done. */
export function endSwitching(): void {
  writeStored(null);
  if (switchingStore.getState().target !== null) switchingStore.setState({ target: null });
}

export function useSwitchingTarget(): SwitchingTarget | null {
  return useStore(switchingStore, (state) => state.target);
}
