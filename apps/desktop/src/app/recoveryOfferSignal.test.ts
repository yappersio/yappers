import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  clearRecoveryOfferPending,
  markRecoveryOfferPending,
  peekRecoveryOfferPending,
} from "./recoveryOfferSignal";

function memoryStorage(): Storage {
  const data = new Map<string, string>();
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (key) => data.get(key) ?? null,
    key: (index) => [...data.keys()][index] ?? null,
    removeItem: (key) => void data.delete(key),
    setItem: (key, value) => void data.set(key, value),
  };
}

describe("the recovery offer flag", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { localStorage: memoryStorage() });
  });

  it("keeps a marked restart until it is cleared", () => {
    markRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(true);
    expect(peekRecoveryOfferPending()).toBe(true);
    clearRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("never offers a start that was not marked for recovery", () => {
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("clears a mark whose restart was refused", () => {
    markRecoveryOfferPending();
    clearRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("survives a storage that refuses every write", () => {
    vi.stubGlobal("window", {
      localStorage: {
        getItem: () => {
          throw new Error("denied");
        },
        setItem: () => {
          throw new Error("denied");
        },
        removeItem: () => {
          throw new Error("denied");
        },
      },
    });
    expect(() => markRecoveryOfferPending()).not.toThrow();
    expect(peekRecoveryOfferPending()).toBe(false);
  });
});
