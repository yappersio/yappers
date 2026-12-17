import { describe, expect, it } from "vitest";

import { BoundedLruCache } from "./boundedLruCache";

describe("BoundedLruCache", () => {
  it("evicts the least recently used entry at the entry bound", () => {
    const cache = new BoundedLruCache<{ bytes: number }>({
      maxEntries: 2,
      maxBytes: 100,
      sizeOf: (value) => value.bytes,
    });
    cache.set("a", { bytes: 1 });
    cache.set("b", { bytes: 1 });
    expect(cache.get("a")).toEqual({ bytes: 1 });
    cache.set("c", { bytes: 1 });
    expect(cache.peek("b")).toBeUndefined();
    expect(cache.peek("a")).toEqual({ bytes: 1 });
    expect(cache.peek("c")).toEqual({ bytes: 1 });
  });

  it("evicts least recently used entries at the approximate byte bound and reports them", () => {
    const evicted: string[] = [];
    const cache = new BoundedLruCache<{ bytes: number }>({
      maxEntries: 10,
      maxBytes: 10,
      sizeOf: (value) => value.bytes,
      onEvict: (_value, key) => evicted.push(key),
    });
    cache.set("a", { bytes: 6 });
    cache.set("b", { bytes: 6 });
    expect(evicted).toEqual(["a"]);
    expect(cache.bytes).toBe(6);
    cache.set("too-big", { bytes: 11 });
    expect(cache.peek("too-big")).toBeUndefined();
    expect(cache.peek("b")).toEqual({ bytes: 6 });
    cache.delete("b");
    expect(evicted).toEqual(["a", "b"]);
  });
});
