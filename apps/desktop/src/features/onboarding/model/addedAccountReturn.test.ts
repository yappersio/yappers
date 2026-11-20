import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../../../bridge/accountsBridge";
import { addedAccountReturn } from "./addedAccountReturn";

function entry(overrides: Partial<AccountSlotEntry>): AccountSlotEntry {
  return {
    slot: "a".repeat(16),
    label: "",
    displayName: null,
    accountId: null,
    hasAvatar: false,
    active: false,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: null,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
    ...overrides,
  };
}

const EMPTY = "e".repeat(16);

describe("Back to {label} in an added account", () => {
  it("is absent on a first run: the only slot is the empty one", () => {
    expect(addedAccountReturn([entry({ slot: EMPTY, state: "setup", active: true })], EMPTY)).toBeNull();
  });

  it("names the most recently used ready account, not an attention slot", () => {
    const older = entry({ slot: "b".repeat(16), label: "Old", lastActiveAtMs: 10 });
    const newer = entry({ slot: "c".repeat(16), label: "New", lastActiveAtMs: 20 });
    const failed = entry({ slot: "d".repeat(16), label: "Broken", state: "attention",
      lastActiveAtMs: 30 });
    expect(addedAccountReturn([older, newer, failed, entry({ slot: EMPTY, state: "setup" })], EMPTY))
      .toBe(newer);
  });

  it("falls back to another non-ready account when no ready one is left", () => {
    const failed = entry({ slot: "b".repeat(16), label: "Broken", state: "attention",
      lastActiveAtMs: 30 });
    expect(addedAccountReturn([failed, entry({ slot: EMPTY, state: "setup" })], EMPTY)).toBe(failed);
  });
});
