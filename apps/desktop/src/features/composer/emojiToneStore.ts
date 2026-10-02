import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import type { EmojiTone } from "./emojiData";
export type { EmojiTone } from "./emojiData";

/** This session's preferred single-person tone. No stored preference or message format changes. */
export const emojiToneStore = createStore<{ tone: EmojiTone; setTone(tone: EmojiTone): void }>((set) => ({
  tone: 0,
  setTone: (tone) => {
    if (Number.isInteger(tone) && tone >= 0 && tone <= 5) set({ tone });
  },
}));
export function useEmojiTone(): EmojiTone { return useStore(emojiToneStore, (state) => state.tone); }
