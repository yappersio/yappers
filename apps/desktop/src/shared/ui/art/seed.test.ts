import { describe, expect, it } from "vitest";

import { between, fnv1a32, intBetween, mulberry32, pick, pickWeighted, subRandom } from "./seed";

describe("seeds (design-system 11.3)", () => {
  it("hashes with FNV-1a 32", () => {
    expect(fnv1a32("")).toBe(0x811c9dc5);
    expect(fnv1a32("a")).toBe(0xe40c292c);
    expect(fnv1a32("foobar")).toBe(0xbf9cf968);
  });

  it("generates the same floats in [0, 1) from the same seed", () => {
    const a = mulberry32(42);
    const b = mulberry32(42);
    const values = Array.from({ length: 1_000 }, () => a());
    expect(values).toEqual(Array.from({ length: 1_000 }, () => b()));
    expect(values.every((value) => value >= 0 && value < 1)).toBe(true);
    expect(new Set(values).size).toBeGreaterThan(990);
  });

  it("keeps sub-seeds independent of each other", () => {
    const skyline = subRandom("space-1", "skyline")();
    expect(subRandom("space-1", "skyline")()).toBe(skyline);
    expect(subRandom("space-1", "landmark")()).not.toBe(skyline);
    expect(subRandom("space-2", "skyline")()).not.toBe(skyline);
  });

  it("draws ranges, picks and weighted picks", () => {
    const random = mulberry32(7);
    for (let index = 0; index < 200; index += 1) {
      const value = between(random, 2, 3);
      expect(value >= 2 && value < 3).toBe(true);
      const whole = intBetween(random, 1, 3);
      expect([1, 2, 3]).toContain(whole);
      expect(["a", "b"]).toContain(pick(random, ["a", "b"]));
      expect(pickWeighted(random, { a: 0, b: 1 })).toBe("b");
    }
  });
});
