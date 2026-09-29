import { describe, expect, it } from "vitest";

import { rememberBounded } from "./boundedMemory";

describe("rememberBounded", () => {
  it("keeps what fits", () => {
    const memory = new Map<string, number>();
    rememberBounded(memory, "a", 1, 3);
    rememberBounded(memory, "b", 2, 3);
    expect([...memory]).toEqual([
      ["a", 1],
      ["b", 2],
    ]);
  });

  it("drops the oldest entries past the bound", () => {
    const memory = new Map<string, number>();
    for (const [index, key] of ["a", "b", "c", "d", "e"].entries()) rememberBounded(memory, key, index, 3);
    expect([...memory.keys()]).toEqual(["c", "d", "e"]);
  });

  it("makes a key set again the newest, so it outlives the ones set after it", () => {
    const memory = new Map<string, number>();
    rememberBounded(memory, "a", 1, 3);
    rememberBounded(memory, "b", 2, 3);
    rememberBounded(memory, "c", 3, 3);
    rememberBounded(memory, "a", 10, 3);
    rememberBounded(memory, "d", 4, 3);
    expect([...memory]).toEqual([
      ["c", 3],
      ["a", 10],
      ["d", 4],
    ]);
  });
});
