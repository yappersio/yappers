import { describe, expect, it } from "vitest";

import { reactionPickerMove } from "./ScopedReactionPicker";
import {
  reactorNames,
  SCOPED_REACTION_CHIPS_MAX,
  SCOPED_REACTION_PICKER,
  SCOPED_REACTORS_SHOWN,
  toggleScopedReaction,
} from "./scopedReactionModel";

const FIRE = String.fromCodePoint(0x1f525);
const HEART = String.fromCodePoint(0x2764);

describe("toggleScopedReaction", () => {
  const chips = [
    { emoji: FIRE, count: 2, reactedByMe: true },
    { emoji: HEART, count: 1, reactedByMe: false },
  ];

  it("adds the reader to a chip, or a new chip at the end", () => {
    expect(toggleScopedReaction(chips, HEART, true)[1]).toEqual({ emoji: HEART, count: 2, reactedByMe: true });
    expect(toggleScopedReaction(chips, "x", true).at(-1)).toEqual({ emoji: "x", count: 1, reactedByMe: true });
  });

  it("withdraws the reader, and drops a chip whose count reaches zero", () => {
    expect(toggleScopedReaction(chips, FIRE, false)[0]).toEqual({ emoji: FIRE, count: 1, reactedByMe: false });
    const alone = [{ emoji: FIRE, count: 1, reactedByMe: true }];
    expect(toggleScopedReaction(alone, FIRE, false)).toEqual([]);
  });

  it("is idempotent, so the inverse call rolls a toggle back whatever landed meanwhile", () => {
    expect(toggleScopedReaction(chips, FIRE, true)).toEqual(chips);
    expect(toggleScopedReaction(chips, HEART, false)).toEqual(chips);
    const added = toggleScopedReaction(chips, HEART, true);
    expect(toggleScopedReaction(added, HEART, false)).toEqual(chips);
  });

  it("never adds a chip past the limit", () => {
    const full = Array.from({ length: SCOPED_REACTION_CHIPS_MAX }, (_, index) => ({
      emoji: `e${index}`,
      count: 1,
      reactedByMe: false,
    }));
    expect(toggleScopedReaction(full, "new", true)).toEqual(full);
  });
});

describe("reactorNames", () => {
  const nameOf = (accountId: string) => accountId.toUpperCase();

  it("names the reader first when it reacted, even beyond the backend's first page", () => {
    expect(reactorNames(["b", "me", "c"], 3, { accountId: "me", reacted: true }, nameOf)).toEqual({
      names: ["ME", "B", "C"],
      more: 0,
    });
    expect(reactorNames(["b", "c"], 5, { accountId: "me", reacted: true }, nameOf).names[0]).toBe("ME");
  });

  it("names at most the shown count, and counts the rest", () => {
    const ids = Array.from({ length: SCOPED_REACTORS_SHOWN + 1 }, (_, index) => `p${index}`);
    const result = reactorNames(ids, 20, { accountId: "me", reacted: false }, nameOf);
    expect(result.names).toHaveLength(SCOPED_REACTORS_SHOWN);
    expect(result.more).toBe(20 - SCOPED_REACTORS_SHOWN);
  });
});

describe("reactionPickerMove", () => {
  const count = SCOPED_REACTION_PICKER.length;

  it("moves by one across and by a row up and down, staying inside the grid", () => {
    expect(reactionPickerMove("ArrowRight", 0, count, 6)).toBe(1);
    expect(reactionPickerMove("ArrowLeft", 0, count, 6)).toBe(0);
    expect(reactionPickerMove("ArrowDown", 2, count, 6)).toBe(8);
    expect(reactionPickerMove("ArrowUp", 2, count, 6)).toBe(2);
    expect(reactionPickerMove("ArrowDown", count - 2, count, 6)).toBe(count - 2);
    expect(reactionPickerMove("End", 0, count, 6)).toBe(count - 1);
    expect(reactionPickerMove("Home", 9, count, 6)).toBe(0);
    expect(reactionPickerMove("a", 3, count, 6)).toBeNull();
  });

  it("holds 24 distinct emoji", () => {
    expect(new Set(SCOPED_REACTION_PICKER).size).toBe(24);
  });
});
