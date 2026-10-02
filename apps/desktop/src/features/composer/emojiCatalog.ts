// Full Unicode/CLDR data loads only on an emoji action. The same promise serves all composers.
import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { loadEmojiDataWorker } from "../../shared/emoji/emojiDataWorker";
import type { EmojiEntry } from "./emojiData";
export { normalizedEmojiHex, normalizedHexcode } from "../../shared/emoji/emojiUnicode";

export interface EmojiCategory {
  id: number;
  key: string;
  en: string;
  tr: string;
}

export interface EmojiCatalog {
  entries: readonly EmojiEntry[];
  all: readonly EmojiEntry[];
  categories: readonly EmojiCategory[];
  byChar: ReadonlyMap<string, EmojiEntry>;
  byHexcode: ReadonlyMap<string, EmojiEntry>;
  byShortcode: ReadonlyMap<string, EmojiEntry>;
  version: "17.0";
  stats: { fullyQualified: number; components: number; total: number; maxUtf16: number; maxUtf8: number };
}

export interface EmojiCatalogState {
  phase: "idle" | "loading" | "ready" | "failed";
  catalog: EmojiCatalog | null;
  error: string | null;
}

export function createEmojiCatalogCache(load: () => Promise<EmojiCatalog>) {
  const store = createStore<EmojiCatalogState>(() => ({ phase: "idle", catalog: null, error: null }));
  let pending: Promise<EmojiCatalog> | null = null;
  function ensure(): Promise<EmojiCatalog> {
    const held = store.getState().catalog;
    if (held !== null) return Promise.resolve(held);
    if (pending !== null) return pending;
    store.setState({ phase: "loading", catalog: null, error: null });
    pending = Promise.resolve().then(load).then((catalog) => {
      store.setState({ phase: "ready", catalog, error: null });
      return catalog;
    }, (error: unknown) => {
      store.setState({ phase: "failed", catalog: null,
        error: error instanceof Error ? error.message : "emoji_catalog_unavailable" });
      throw error;
    }).finally(() => { pending = null; });
    return pending;
  }
  return { store, load: ensure };
}

const cache = createEmojiCatalogCache(() => loadEmojiDataWorker<EmojiCatalog>(() =>
  new Worker(new URL("./emojiCatalog.worker.ts", import.meta.url), { type: "module" })));
export const emojiCatalogStore = cache.store;
export const loadEmojiCatalog = cache.load;

export function getLoadedEmojiCatalog(): EmojiCatalog | null {
  return emojiCatalogStore.getState().catalog;
}

export function useEmojiCatalog(enabled: boolean): EmojiCatalogState {
  const state = useStore(emojiCatalogStore);
  useEffect(() => {
    if (enabled && emojiCatalogStore.getState().phase === "idle") void loadEmojiCatalog().catch(() => undefined);
  }, [enabled]);
  return state;
}
