import { describe, expect, it } from "vitest";

import { applyPendingReactions, changedReactions } from "./dmReactionDebounce";

describe("DM reaction debounce", () => {
  const chips = [{ emoji: "👍", count: 2, reactedByMe: false }];

  it("shows pending toggles over the archived chips", () => {
    const pending = new Map([
      ["👍", { initial: false, latest: true }],
      ["🎉", { initial: false, latest: true }],
    ]);
    expect(applyPendingReactions(chips, pending)).toEqual([
      { emoji: "👍", count: 3, reactedByMe: true },
      { emoji: "🎉", count: 1, reactedByMe: true },
    ]);
  });

  it("sends nothing for a toggle that ends where it began", () => {
    const pending = new Map([
      ["👍", { initial: false, latest: false }],
      ["🎉", { initial: false, latest: true }],
    ]);
    expect(changedReactions(pending)).toEqual([["🎉", true]]);
  });
});
