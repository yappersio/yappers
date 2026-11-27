import { describe, expect, it } from "vitest";

import { isChatLockSubmit } from "./chatLockKeyboard";

function enter(overrides: Partial<{ repeat: boolean; isComposing: boolean; keyCode: number }> = {}) {
  return { key: "Enter", repeat: false, isComposing: false, keyCode: 13, ...overrides };
}

describe("the chat-lock password Enter", () => {
  it("submits once on a plain Enter", () => {
    expect(isChatLockSubmit(enter(), false)).toBe(true);
  });

  it("ignores a held Enter and an attempt already in flight", () => {
    expect(isChatLockSubmit(enter({ repeat: true }), false)).toBe(false);
    expect(isChatLockSubmit(enter(), true)).toBe(false);
  });

  it("ignores an IME commit and every other key", () => {
    expect(isChatLockSubmit(enter({ keyCode: 229 }), false)).toBe(false);
    expect(isChatLockSubmit({ ...enter(), key: "Escape" }, false)).toBe(false);
  });
});
