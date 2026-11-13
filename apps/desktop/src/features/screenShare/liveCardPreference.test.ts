import { describe, expect, it } from "vitest";

import {
  createLiveCardStore,
  readLiveCardCollapsed,
  writeLiveCardCollapsed,
} from "./liveCardPreference";

function memory() {
  const values = new Map<string, string>();
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    removeItem: (key: string) => {
      values.delete(key);
    },
  };
}

describe("live card preference", () => {
  it("is folded until this device opens it", () => {
    const storage = memory();
    expect(readLiveCardCollapsed(storage)).toBe(true);
    writeLiveCardCollapsed(false, storage);
    expect(readLiveCardCollapsed(storage)).toBe(false);
    writeLiveCardCollapsed(true, storage);
    expect(readLiveCardCollapsed(storage)).toBe(true);
  });

  it("shares the fold with the card and remembers an opened card across visits", () => {
    const storage = memory();
    const store = createLiveCardStore(storage);
    let heard = 0;
    const unsubscribe = store.subscribe(() => {
      heard += 1;
    });
    expect(store.getCollapsed()).toBe(true);
    store.toggle();
    expect(store.getCollapsed()).toBe(false);
    expect(readLiveCardCollapsed(storage)).toBe(false);
    expect(heard).toBe(1);
    const restored = createLiveCardStore(storage);
    expect(restored.getCollapsed()).toBe(false);
    restored.toggle();
    expect(readLiveCardCollapsed(storage)).toBe(true);
    unsubscribe();
    restored.toggle();
    expect(heard).toBe(1);
  });

  it("folds when storage is blocked", () => {
    const blocked = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readLiveCardCollapsed(blocked)).toBe(true);
    const store = createLiveCardStore(blocked);
    expect(store.getCollapsed()).toBe(true);
    store.toggle();
    expect(store.getCollapsed()).toBe(false);
  });
});
