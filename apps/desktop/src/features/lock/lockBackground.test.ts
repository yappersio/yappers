import { describe, expect, it } from "vitest";

import { nextLockBackground, readLockBackground, writeLockBackground } from "./lockBackground";

function memory(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial));
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  };
}

describe("the lock screen's backdrop choice", () => {
  it("cycles look art, black, flat colour, and remembers the choice", () => {
    expect(nextLockBackground("art")).toBe("black");
    expect(nextLockBackground("black")).toBe("colour");
    expect(nextLockBackground("colour")).toBe("art");
    const store = memory();
    writeLockBackground("colour", store);
    expect(readLockBackground(store)).toBe("colour");
  });

  it("starts on the look's art when the stored value is missing or unknown", () => {
    expect(readLockBackground(memory())).toBe("art");
    expect(readLockBackground(memory({ "hub.lock.background": "purple" }))).toBe("art");
  });
});
