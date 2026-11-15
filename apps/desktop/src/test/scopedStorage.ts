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

/**
 * Stubs the page's `indexedDB` with a small in-memory one: each database
 * has one key-value object store per name, enough for `get`, `put`,
 * `delete` and `clear` in a transaction. Answers the opened database names.
 */
export function useMemoryIndexedDb(): { opened: string[] } {
  const databases = new Map<string, Map<string, Map<IDBValidKey, unknown>>>();
  const opened: string[] = [];
  const later = (run: () => void) => void Promise.resolve().then(run);
  const factory = {
    open(name: string) {
      opened.push(name);
      const stores = databases.get(name) ?? new Map<string, Map<IDBValidKey, unknown>>();
      databases.set(name, stores);
      const created = databases.get(name)!.size === 0;
      const db = {
        createObjectStore: (store: string) => void stores.set(store, new Map()),
        transaction: (store: string) => {
          const transaction: Record<string, unknown> = {};
          const rows = stores.get(store)!;
          const request = (result: () => unknown) => {
            const pending: Record<string, unknown> = {};
            later(() => {
              pending.result = result();
              (pending.onsuccess as (() => void) | undefined)?.();
            });
            return pending;
          };
          transaction.objectStore = () => ({
            get: (key: IDBValidKey) => request(() => rows.get(key)),
            put: (value: unknown, key: IDBValidKey) => request(() => rows.set(key, value)),
            delete: (key: IDBValidKey) => request(() => rows.delete(key)),
            clear: () => request(() => rows.clear()),
          });
          later(() => later(() => (transaction.oncomplete as (() => void) | undefined)?.()));
          return transaction;
        },
      };
      const openRequest: Record<string, unknown> = { result: db };
      later(() => {
        if (created) (openRequest.onupgradeneeded as (() => void) | undefined)?.();
        (openRequest.onsuccess as (() => void) | undefined)?.();
      });
      return openRequest;
    },
  };
  vi.stubGlobal("indexedDB", factory);
  return { opened };
}
