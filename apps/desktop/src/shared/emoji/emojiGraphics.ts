import { useEffect, useMemo } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { loadEmojiDataWorker } from "./emojiDataWorker";
import { normalizedEmojiHex } from "./emojiUnicode";

export interface EmojiGraphic { body: string; width: number; height: number }
interface GraphicsState {
  phase: "idle" | "loading" | "ready" | "failed";
  graphics: ReadonlyMap<string, EmojiGraphic> | null;
}
export function createEmojiGraphicsCache(load: () => Promise<ReadonlyMap<string, EmojiGraphic>>) {
  const store = createStore<GraphicsState>(() => ({ phase: "idle", graphics: null }));
  let pending: Promise<ReadonlyMap<string, EmojiGraphic>> | null = null;
  function ensure(): Promise<ReadonlyMap<string, EmojiGraphic>> {
    const held = store.getState().graphics;
    if (held !== null) return Promise.resolve(held);
    if (pending !== null) return pending;
    store.setState({ phase: "loading", graphics: null });
    pending = Promise.resolve().then(load).then((graphics) => {
      store.setState({ phase: "ready", graphics });
      return graphics;
    }, (error: unknown) => {
      store.setState({ phase: "failed", graphics: null });
      throw error;
    }).finally(() => { pending = null; });
    return pending;
  }
  return { store, load: ensure };
}

const cache = createEmojiGraphicsCache(() => loadEmojiDataWorker<ReadonlyMap<string, EmojiGraphic>>(() =>
  new Worker(new URL("./emojiGraphics.worker.ts", import.meta.url), { type: "module" })));
export const emojiGraphicsStore = cache.store;
export const loadEmojiGraphics = cache.load;

export function useEmojiGraphic(char: string): { phase: GraphicsState["phase"]; graphic: EmojiGraphic | null } {
  // Only this glyph's drawing and the load phase: another glyph arriving does not re-render it.
  const hex = useMemo(() => normalizedEmojiHex(char), [char]);
  const phase = useStore(emojiGraphicsStore, (state) => state.phase);
  const graphic = useStore(emojiGraphicsStore, (state) => state.graphics?.get(hex) ?? null);
  useEffect(() => {
    if (char !== "" && emojiGraphicsStore.getState().phase === "idle") void loadEmojiGraphics().catch(() => undefined);
  }, [char]);
  return { phase, graphic };
}

/** Isolated tone/hair components have no Twemoji drawing; their labelled controls use swatches. */
export function emojiComponentSwatch(char: string): string | null {
  switch (normalizedEmojiHex(char)) {
    case "1F3FB": return "#f7dece";
    case "1F3FC": return "#f3d2a2";
    case "1F3FD": return "#d5ab88";
    case "1F3FE": return "#af7e57";
    case "1F3FF": return "#7c533e";
    case "1F9B0": return "#d35f2b";
    case "1F9B1": return "#704b36";
    case "1F9B2": return "#e5bb98";
    case "1F9B3": return "#e6e7e8";
    default: return null;
  }
}
