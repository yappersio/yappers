import { describe, expect, it } from "vitest";

import { pickedWords, pickReady, togglePick } from "./wordPickModel";

const CANDIDATES = ["hard", "live", "across", "merge", "acoustic", "action", "lumber"];

describe("word picker model", () => {
  it("HUNT-pairing-1: turns Match on after any four picks, right or wrong", () => {
    const wrong = [0, 1, 3, 5].reduce<number[]>((selected, index) => togglePick(selected, index), []);
    const right = [0, 1, 3, 6].reduce<number[]>((selected, index) => togglePick(selected, index), []);
    expect(pickReady(wrong)).toBe(true);
    expect(pickReady(right)).toBe(true);
    expect(pickReady([0, 1, 3])).toBe(false);
    expect(pickedWords(CANDIDATES, wrong)).toEqual(["hard", "live", "merge", "action"]);
  });

  it("toggles a position off and ignores a fifth pick", () => {
    expect(togglePick([0, 1], 1)).toEqual([0]);
    expect(togglePick([0, 1, 2, 3], 4)).toEqual([0, 1, 2, 3]);
  });

  it("HUNT-pairing-2: a repeated word is two positions, both pickable", () => {
    const repeated = ["multiply", "acoustic", "convince", "multiply", "across", "repair", "action"];
    const selected = [0, 2, 3, 5].reduce<number[]>((picked, index) => togglePick(picked, index), []);
    expect(pickReady(selected)).toBe(true);
    expect(pickedWords(repeated, selected).sort()).toEqual(["convince", "multiply", "multiply", "repair"]);
  });
});
