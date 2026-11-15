// Test helpers for account-scoped storage (shared/storage/scopedStorage.ts).
// The module reads the slot mirror at import, so a test sets the mirror with
// `useSlot`, then re-imports the store under test after `vi.resetModules()`.
import { vi } from "vitest";

/** An in-memory `Storage`. */
export function memoryStorage(entries: Record<string, string> = {}): Storage {
  const data = new Map<string, string>(Object.entries(entries));
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (key) => data.get(key) ?? null,
    key: (index) => [...data.keys()][index] ?? null,
    removeItem: (key) => void data.delete(key),
    setItem: (key, value) => void data.set(key, String(value)),
  };
}

/**
 * Stubs the page's local storage with the slot mirror set to `slot` and
 * answers it. Pass the storage of an earlier call to keep its contents.
 */
export function useSlot(slot: string, local: Storage = memoryStorage()): Storage {
  local.setItem("yappers.active-slot.v1", slot);
  vi.stubGlobal("localStorage", local);
  return local;
}
