import { describe, expect, it } from "vitest";

import {
  EMPTY_MEMBER_SELECTION,
  canSelectMember,
  joinRateAfter,
  massDenyBatches,
  mergeMassDeny,
  pruneMemberSelection,
  summarizeMassDeny,
  timeoutLeftParts,
  timeoutUntilText,
  timeoutsByAccount,
  toggleMemberSelection,
} from "./scopedModerationPackModel";

const ORDER = ["a", "b", "c", "d", "e"];

describe("timeoutLeftParts", () => {
  it("rounds up to the coarsest whole unit", () => {
    expect(timeoutLeftParts(0)).toBeNull();
    expect(timeoutLeftParts(-5)).toBeNull();
    expect(timeoutLeftParts(1)).toEqual({ unit: "second", value: 1 });
    expect(timeoutLeftParts(59_000)).toEqual({ unit: "second", value: 59 });
    expect(timeoutLeftParts(60_000)).toEqual({ unit: "minute", value: 1 });
    expect(timeoutLeftParts(61_000)).toEqual({ unit: "minute", value: 2 });
    expect(timeoutLeftParts(3_540_000)).toEqual({ unit: "minute", value: 59 });
    expect(timeoutLeftParts(3_600_000)).toEqual({ unit: "hour", value: 1 });
    expect(timeoutLeftParts(82_800_000)).toEqual({ unit: "hour", value: 23 });
    expect(timeoutLeftParts(86_399_000)).toEqual({ unit: "day", value: 1 });
    expect(timeoutLeftParts(86_400_000)).toEqual({ unit: "day", value: 1 });
    expect(timeoutLeftParts(604_800_000)).toEqual({ unit: "day", value: 7 });
  });
});

describe("timeoutsByAccount", () => {
  it("keys each timeout by its account", () => {
    const map = timeoutsByAccount([{ accountId: "a", untilMs: 5 }]);
    expect(map.get("a")).toBe(5);
    expect(map.get("b")).toBeUndefined();
  });
});

describe("timeoutUntilText", () => {
  const now = Date.UTC(2026, 10, 27, 10, 0, 0);
  it("says only the time while the timeout ends today", () => {
    const text = timeoutUntilText(now + 3_600_000, now, "en-GB", "UTC");
    expect(text).toBe("11:00");
  });
  it("adds the date when it ends another day", () => {
    const text = timeoutUntilText(now + 86_400_000, now, "en-GB", "UTC");
    expect(text).toContain("28");
    expect(text).toContain("10:00");
    expect(text.length).toBeGreaterThan("10:00".length);
  });
});

describe("toggleMemberSelection", () => {
  it("flips one row and remembers it as the anchor", () => {
    const first = toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "b", false);
    expect([...first.selected]).toEqual(["b"]);
    expect(first.anchor).toBe("b");
    const second = toggleMemberSelection(first, ORDER, "b", false);
    expect(second.selected.size).toBe(0);
  });

  it("selects the range from the anchor with shift, in either direction", () => {
    const anchored = toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "b", false);
    const down = toggleMemberSelection(anchored, ORDER, "d", true);
    expect([...down.selected].sort()).toEqual(["b", "c", "d"]);
    const up = toggleMemberSelection(toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "d", false), ORDER, "b", true);
    expect([...up.selected].sort()).toEqual(["b", "c", "d"]);
  });

  it("clears the range when the shift-click unticks", () => {
    const all = toggleMemberSelection(toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "a", false), ORDER, "e", true);
    expect(all.selected.size).toBe(5);
    const cleared = toggleMemberSelection(all, ORDER, "b", true);
    expect([...cleared.selected]).toEqual(["a"]);
  });

  it("falls back to one row when the anchor is gone, and ignores a row that cannot be ticked", () => {
    const anchored = toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "b", false);
    const noAnchor = toggleMemberSelection(anchored, ["a", "c", "d"], "d", true);
    expect([...noAnchor.selected].sort()).toEqual(["b", "d"]);
    expect(toggleMemberSelection(anchored, ORDER, "zzz", false)).toBe(anchored);
  });
});

describe("pruneMemberSelection", () => {
  it("drops members that left and keeps the object when none did", () => {
    const state = toggleMemberSelection(toggleMemberSelection(EMPTY_MEMBER_SELECTION, ORDER, "a", false), ORDER, "c", false);
    expect(pruneMemberSelection(state, new Set(ORDER))).toBe(state);
    const pruned = pruneMemberSelection(state, new Set(["a", "b"]));
    expect([...pruned.selected]).toEqual(["a"]);
    expect(pruned.anchor).toBeNull();
  });
});

describe("canSelectMember", () => {
  it("never offers the reader or the owner", () => {
    expect(canSelectMember({ isLocal: false, isOwner: false })).toBe(true);
    expect(canSelectMember({ isLocal: true, isOwner: false })).toBe(false);
    expect(canSelectMember({ isLocal: false, isOwner: true })).toBe(false);
  });
});

describe("mass removal", () => {
  it("splits into batches of at most 500", () => {
    const ids = Array.from({ length: 1_201 }, (_unused, index) => `m${index}`);
    expect(massDenyBatches(ids).map((batch) => batch.length)).toEqual([500, 500, 201]);
    expect(massDenyBatches([])).toEqual([]);
  });

  it("merges the batches and counts what happened by reason", () => {
    const merged = mergeMassDeny([
      { denied: ["a", "b"], skipped: [{ accountId: "c", reason: "privileged" }] },
      { denied: ["d"], skipped: [{ accountId: "e", reason: "privileged" }, { accountId: "f", reason: "alreadyBanned" }] },
    ]);
    expect(merged.denied).toEqual(["a", "b", "d"]);
    expect(summarizeMassDeny(merged)).toEqual({
      denied: 3,
      skipped: 3,
      byReason: [
        { reason: "privileged", count: 2 },
        { reason: "alreadyBanned", count: 1 },
      ],
    });
  });

  it("reports no skips as none", () => {
    expect(summarizeMassDeny({ denied: ["a"], skipped: [] })).toEqual({ denied: 1, skipped: 0, byReason: [] });
  });
});

describe("joinRateAfter", () => {
  it("turns on with the default window and off with both zero", () => {
    expect(joinRateAfter({ maxJoins: 0, perMinutes: 0 }, { maxJoins: 20 })).toEqual({ maxJoins: 20, perMinutes: 10 });
    expect(joinRateAfter({ maxJoins: 20, perMinutes: 5 }, { maxJoins: 0 })).toEqual({ maxJoins: 0, perMinutes: 0 });
  });

  it("keeps the window while the joins change and changes the window only while a rate is on", () => {
    expect(joinRateAfter({ maxJoins: 20, perMinutes: 5 }, { maxJoins: 50 })).toEqual({ maxJoins: 50, perMinutes: 5 });
    expect(joinRateAfter({ maxJoins: 20, perMinutes: 5 }, { perMinutes: 60 })).toEqual({ maxJoins: 20, perMinutes: 60 });
    const off = { maxJoins: 0, perMinutes: 0 };
    expect(joinRateAfter(off, { perMinutes: 60 })).toBe(off);
  });
});
