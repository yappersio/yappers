import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../bridge/accountsBridge";
import { routedNoticeLabel, routedTapAccount } from "./routedPush";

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
    lastActiveAtMs: 1,
    pushWaiting: false,
    ...overrides,
  };
}

describe("a routed push tap", () => {
  it("opens the only inactive account that is waiting", () => {
    const waiting = entry({ slot: "b".repeat(16), label: "Work", pushWaiting: true });
    expect(routedTapAccount([entry({ active: true }), waiting])).toBe(waiting);
  });

  it("opens nothing while the active account alone is waiting", () => {
    expect(routedTapAccount([entry({ active: true, pushWaiting: true })])).toBeNull();
  });

  it("opens nothing when two inactive accounts wait: the tap names no slot", () => {
    expect(routedTapAccount([
      entry({ active: true }),
      entry({ slot: "b".repeat(16), pushWaiting: true }),
      entry({ slot: "c".repeat(16), pushWaiting: true }),
    ])).toBeNull();
  });

  it("names a routed notice by its local label only, never a display name", () => {
    expect(routedNoticeLabel(entry({ label: "Work", displayName: "Deniz Yılmaz" }))).toBe("Work");
    expect(routedNoticeLabel(entry({ label: "", displayName: "Deniz Yılmaz" }))).toBeNull();
  });
});
