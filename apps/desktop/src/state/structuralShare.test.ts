import { describe, expect, it } from "vitest";

import { shareStructure } from "./structuralShare";

describe("shareStructure", () => {
  it("returns the previous value when the next one is deep-equal", () => {
    const previous = { a: [1, 2, { b: "x" }], c: null };
    expect(shareStructure(previous, { a: [1, 2, { b: "x" }], c: null })).toBe(previous);
  });

  it("keeps unchanged subtrees and replaces changed ones", () => {
    const previous = { revision: 1, contacts: [{ id: "a" }, { id: "b" }], backend: { state: "ready" } };
    const next = { revision: 2, contacts: [{ id: "a" }, { id: "b" }], backend: { state: "error" } };
    const shared = shareStructure(previous, next);
    expect(shared).not.toBe(previous);
    expect(shared).toEqual(next);
    expect(shared.contacts).toBe(previous.contacts);
    expect(shared.backend).not.toBe(previous.backend);
  });

  it("keeps equal array items when the array itself changed", () => {
    const first = { id: "a" };
    const shared = shareStructure([first], [{ id: "a" }, { id: "b" }]);
    expect(shared).toHaveLength(2);
    expect(shared[0]).toBe(first);
  });

  it("treats added, removed and undefined keys as changes", () => {
    const previous: Record<string, unknown> = { a: 1 };
    expect(shareStructure(previous, { a: 1, b: undefined })).not.toBe(previous);
    expect(shareStructure({ a: 1, b: 2 }, { a: 1 })).toEqual({ a: 1 });
  });

  it("compares non-plain objects by identity", () => {
    const previous = { map: new Map([["a", 1]]) };
    const next = { map: new Map([["a", 1]]) };
    expect(shareStructure(previous, next).map).toBe(next.map);
  });
});
