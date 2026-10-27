import { expect, it } from "vitest";
import { foreignReactionIncreases } from "./reactionChanges";
it("does not announce the initial snapshot or our own reaction", () => {
  expect(foreignReactionIncreases(undefined, [{ emoji: "👍", count: 3, reactedByMe: false }])).toEqual([]);
  expect(foreignReactionIncreases([], [{ emoji: "👍", count: 1, reactedByMe: true }])).toEqual([]);
});
it("finds foreign increases while ignoring our add/remove and count decreases", () => {
  const before = [{ emoji: "👍", count: 2, reactedByMe: true }];
  expect(foreignReactionIncreases(before, [{ emoji: "👍", count: 2, reactedByMe: false }])).toEqual(["👍"]);
  expect(foreignReactionIncreases(before, [{ emoji: "👍", count: 1, reactedByMe: false }])).toEqual([]);
  expect(foreignReactionIncreases(before, [{ emoji: "👍", count: 3, reactedByMe: true }])).toEqual(["👍"]);
});
