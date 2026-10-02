import { afterEach, describe, expect, it, vi } from "vitest";

import { emojiToneStore, type EmojiTone } from "./emojiToneStore";

afterEach(() => { emojiToneStore.getState().setTone(0); vi.unstubAllGlobals(); });
describe("session emoji tone selection", () => {
  it("changes the tone without reading or writing a persisted preference", () => {
    const getItem = vi.fn();
    const setItem = vi.fn();
    vi.stubGlobal("localStorage", { getItem, setItem });
    emojiToneStore.getState().setTone(3);
    expect(emojiToneStore.getState().tone).toBe(3);
    expect(getItem).not.toHaveBeenCalled();
    expect(setItem).not.toHaveBeenCalled();
  });
  it("ignores values outside the supported default and five skin tones", () => {
    for (const value of [-1, 6, 2.5, Number.NaN]) emojiToneStore.getState().setTone(value as EmojiTone);
    expect(emojiToneStore.getState().tone).toBe(0);
  });
});
