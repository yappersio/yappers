import { describe, expect, it } from "vitest";

import { documentAttended } from "./windowAttention";

const doc = (visibilityState: DocumentVisibilityState, focused: boolean) => ({
  visibilityState,
  hasFocus: () => focused,
});

describe("documentAttended", () => {
  it("is true for a visible, focused window", () => {
    expect(documentAttended(doc("visible", true))).toBe(true);
  });

  it("is false for a window that is in the background", () => {
    expect(documentAttended(doc("visible", false))).toBe(false);
  });

  it("is false for a window that is hidden, even one that still reports focus (the tray)", () => {
    expect(documentAttended(doc("hidden", false))).toBe(false);
    expect(documentAttended(doc("hidden", true))).toBe(false);
  });
});
