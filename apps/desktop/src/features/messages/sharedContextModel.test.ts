import { describe, expect, it } from "vitest";

import { sharedPanelOpen, toggleSharedPanel } from "./sharedContextModel";

describe("the shared-content panel's place in the context column", () => {
  it("reads as open only while the column shows it, never closed under it", () => {
    expect(sharedPanelOpen({ shared: true, columnShown: true })).toBe(true);
    expect(sharedPanelOpen({ shared: true, columnShown: false })).toBe(false);
    expect(sharedPanelOpen({ shared: false, columnShown: true })).toBe(false);
  });

  it("toggles back to the profile when shown, and otherwise opens it and shows the column", () => {
    const back = { shared: false, reveal: false };
    const open = { shared: true, reveal: true };
    expect(toggleSharedPanel({ shared: true, columnShown: true })).toEqual(back);
    expect(toggleSharedPanel({ shared: false, columnShown: true })).toEqual(open);
    expect(toggleSharedPanel({ shared: false, columnShown: false })).toEqual(open);
    // Closed under it, the panel opens again rather than reading as shown.
    expect(toggleSharedPanel({ shared: true, columnShown: false })).toEqual(open);
  });
});
