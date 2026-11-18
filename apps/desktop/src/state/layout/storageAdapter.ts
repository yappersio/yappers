import { UI_LAYOUT_MAX_BYTES } from "./schema";
import { accountStorage } from "../../shared/storage/scopedStorage";

export interface UiLayoutStorage {
  read(accountId: string): Promise<string | null>;
  replace(accountId: string, value: string): Promise<void>;
  remove(accountId: string): Promise<void>;
}

const STORAGE_PREFIX = "hub.ui-layout.v1.";

export function createBrowserUiLayoutStorage(
  getStorage: () => Storage = () => accountStorage,
): UiLayoutStorage {
  return {
    async read(accountId) {
      const value = getStorage().getItem(storageKey(accountId));
      if (value !== null && byteLength(value) > UI_LAYOUT_MAX_BYTES) {
        getStorage().removeItem(storageKey(accountId));
        return null;
      }
      return value;
    },
    async replace(accountId, value) {
      if (byteLength(value) > UI_LAYOUT_MAX_BYTES) {
        throw new Error("ui_layout_too_large");
      }
      // Web Storage setItem replaces one key as one synchronous operation.
      getStorage().setItem(storageKey(accountId), value);
    },
    async remove(accountId) {
      getStorage().removeItem(storageKey(accountId));
    },
  };
}

export function storageKey(accountId: string): string {
  return `${STORAGE_PREFIX}${encodeURIComponent(accountId)}`;
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}
