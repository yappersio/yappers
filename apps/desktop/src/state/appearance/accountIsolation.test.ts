import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";
import { APPEARANCE_STORAGE_KEY } from "./appearanceSchema";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("appearance storage per account", () => {
  it("does not show account A's look or Space places to account B", async () => {
    const local = useSlot(SLOT_A);
    vi.resetModules();
    const a = await import("./appearanceStore");
    const artA = await import("./spaceArtStore");
    a.appearanceStore.getState().pick({ selection: { kind: "fixed", look: "terminal-dark" }, schemePreference: "dark" });
    artA.setSpaceArt("space-1", artA.lookDefaultPlace("terminal-dark"));
    expect(artA.spaceArtStore.getState().entries["space-1"]).toBeDefined();
    expect(a.appearanceStore.getState().committed.selection).toEqual({ kind: "fixed", look: "terminal-dark" });
    expect(local.getItem(`a.${SLOT_A}.${APPEARANCE_STORAGE_KEY}`)).not.toBeNull();

    useSlot(SLOT_B, local);
    vi.resetModules();
    const b = await import("./appearanceStore");
    const artB = await import("./spaceArtStore");
    const { DEFAULT_APPEARANCE } = await import("./appearanceSchema");
    expect(b.appearanceStore.getState().committed).toEqual(DEFAULT_APPEARANCE);
    expect(b.appearanceStore.getState().firstRun).toBe(true);
    expect(artB.spaceArtStore.getState().entries).toEqual({});
  });
});
