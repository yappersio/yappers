import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { readPhotoSize, sniffPhotoKind } from "../../shared/ui/photo/photoSource";
import { SPACE_ICON_TARGET_BYTES } from "../scopedSpaces/spaceIconPhoto";
import { accountStorage } from "../../shared/storage/scopedStorage";

export type FolderArt = { kind: "icon"; iconId: string } | { kind: "photo"; url: string };
export const FOLDER_ART_STORAGE_PREFIX = "hub.dock-folder-art.v1:";
export const FOLDER_ART_MAX_SERIALIZED_LENGTH = 8 * 1_048_576;

/**
 * The bytes of a stored photo, or `null` when the value is not one this device keeps: canonical
 * base64 of a PNG or JPEG whose bytes say the same kind, square, at most 512 px a side and
 * `SPACE_ICON_TARGET_BYTES` long. The stored value stays a `data:` URL; it is shown through a
 * `blob:` URL (`folderArtPhotoLease.ts`), which the app's `img-src` allows.
 */
export function decodeFolderArtPhoto(url: string): Blob | null {
  if (url.length > Math.ceil(SPACE_ICON_TARGET_BYTES / 3) * 4 + 64) return null;
  const encoded = /^data:image\/(png|jpeg);base64,([A-Za-z0-9+/]+={0,2})$/u.exec(url);
  if (encoded === null) return null;
  try {
    const raw = atob(encoded[2]);
    if (raw.length === 0 || raw.length > SPACE_ICON_TARGET_BYTES || btoa(raw) !== encoded[2]) return null;
    const bytes = Uint8Array.from(raw, (char) => char.charCodeAt(0));
    const kind = sniffPhotoKind(bytes);
    if (kind !== encoded[1]) return null;
    const size = readPhotoSize(bytes, kind);
    if (size === null || size.width < 1 || size.width !== size.height || size.width > 512) return null;
    return new Blob([bytes], { type: `image/${kind}` });
  } catch {
    return null;
  }
}

/** Local cropped photos never enter the strict synced layout or the background bank's GC. */
export function parseFolderArt(value: unknown): FolderArt | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const row = value as Record<string, unknown>;
  if (Object.keys(row).length !== 2) return null;
  if (row.kind === "icon" && typeof row.iconId === "string" && row.iconId.length <= 100 &&
    /^[a-z0-9]+(?:-[a-z0-9]+)*$/u.test(row.iconId)) return { kind: "icon", iconId: row.iconId };
  if (row.kind !== "photo" || typeof row.url !== "string" || decodeFolderArtPhoto(row.url) === null) {
    return null;
  }
  return { kind: "photo", url: row.url };
}

export interface FolderArtState {
  accountId: string | null;
  folders: ReadonlySet<string>;
  entries: Readonly<Record<string, FolderArt>>;
  /** Called only for a hydrated current-account, committed layout. */
  hydrate(accountId: string, folderIds: readonly string[]): void;
  set(accountId: string, folderId: string, art: FolderArt | null): boolean;
  deactivate(): void;
}

type ArtStorage = Pick<Storage, "getItem" | "setItem">;
function emptyEntries(): Record<string, FolderArt> { return Object.create(null); }

export function createFolderArtStore(storage: () => ArtStorage | null) {
  return createStore<FolderArtState>()((set, get) => ({
    accountId: null, folders: new Set(), entries: emptyEntries(),
    deactivate() { set({ accountId: null, folders: new Set(), entries: emptyEntries() }); },
    hydrate(accountId, folderIds) {
      const folders = new Set(folderIds);
      let input: unknown;
      try {
        const serialized = storage()?.getItem(`${FOLDER_ART_STORAGE_PREFIX}${accountId}`) ?? null;
        input = serialized === null || serialized.length > FOLDER_ART_MAX_SERIALIZED_LENGTH ? null : JSON.parse(serialized);
      } catch { input = null; }
      const entries = emptyEntries();
      if (typeof input === "object" && input !== null && !Array.isArray(input)) {
        for (const [id, value] of Object.entries(input)) {
          if (!folders.has(id)) continue;
          const art = parseFolderArt(value);
          if (art !== null) entries[id] = art;
        }
        // The layout publishes after a successful write, so removed folder art is now orphaned.
        if (Object.keys(input).length !== Object.keys(entries).length) {
          try { storage()?.setItem(`${FOLDER_ART_STORAGE_PREFIX}${accountId}`, JSON.stringify(entries)); } catch { /* Keep the live view correct. */ }
        }
      }
      set({ accountId, folders, entries });
    },
    set(accountId, folderId, art) {
      const current = get();
      if (current.accountId !== accountId || !current.folders.has(folderId) ||
        (art !== null && parseFolderArt(art) === null)) return false;
      const next = Object.assign(emptyEntries(), current.entries);
      if (art === null) delete next[folderId];
      else next[folderId] = art;
      const serialized = JSON.stringify(next);
      if (serialized.length > FOLDER_ART_MAX_SERIALIZED_LENGTH) return false;
      try {
        const target = storage();
        if (target === null) return false;
        target.setItem(`${FOLDER_ART_STORAGE_PREFIX}${accountId}`, serialized);
      } catch { return false; }
      set({ entries: next });
      return true;
    },
  }));
}

export const folderArtStore = createFolderArtStore(() => accountStorage);
export function folderArtForAccount(state: FolderArtState, accountId: string, folderId: string): FolderArt | undefined {
  return state.accountId === accountId ? state.entries[folderId] : undefined;
}
export function useFolderArt(accountId: string, folderId: string): FolderArt | undefined {
  return useStore(folderArtStore, (state) => folderArtForAccount(state, accountId, folderId));
}
