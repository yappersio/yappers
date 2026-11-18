import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../test/scopedStorage";

const SLOT = "0123456789abcdef";

/** Re-imports the flag over the open account's storage. */
async function load() {
  vi.resetModules();
  return import("./recoveryOfferSignal");
}

describe("the recovery offer flag", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("keeps a marked restart until it is cleared", async () => {
    useSlot(SLOT);
    const { clearRecoveryOfferPending, markRecoveryOfferPending, peekRecoveryOfferPending } = await load();
    markRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(true);
    expect(peekRecoveryOfferPending()).toBe(true);
    clearRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("never offers a start that was not marked for recovery", async () => {
    useSlot(SLOT);
    const { peekRecoveryOfferPending } = await load();
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("clears a mark whose restart was refused", async () => {
    useSlot(SLOT);
    const { clearRecoveryOfferPending, markRecoveryOfferPending, peekRecoveryOfferPending } = await load();
    markRecoveryOfferPending();
    clearRecoveryOfferPending();
    expect(peekRecoveryOfferPending()).toBe(false);
  });

  it("survives a storage that refuses every write", async () => {
    const refusing = {
      getItem: (key: string) => {
        if (key === "yappers.active-slot.v1") return SLOT;
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    };
    vi.stubGlobal("localStorage", refusing);
    const { markRecoveryOfferPending, peekRecoveryOfferPending } = await load();
    expect(() => markRecoveryOfferPending()).not.toThrow();
    expect(peekRecoveryOfferPending()).toBe(false);
  });
});
