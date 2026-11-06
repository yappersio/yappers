import { expect, it } from "vitest";

import { createKeptElement } from "./keptElement";

it("makes one element per key, hands it out again, and releases it once the key is gone", () => {
  const made: number[] = [];
  const released: string[] = [];
  const kept = createKeptElement((key: number) => {
    made.push(key);
    return `element ${key}`;
  }, (element) => void released.push(element));

  expect(kept.take(1)).toBe("element 1");
  expect(kept.take(1)).toBe("element 1");
  expect(made).toEqual([1]);

  // The same key stands: nothing is released.
  kept.keepOnly(1);
  expect(released).toEqual([]);

  // A new key replaces the old element, released first.
  expect(kept.take(2)).toBe("element 2");
  expect(released).toEqual(["element 1"]);

  // The key ended: released once, and a later release is nothing.
  kept.keepOnly(null);
  kept.keepOnly(null);
  kept.keepOnly(3);
  expect(released).toEqual(["element 1", "element 2"]);
  expect(kept.take(2)).toBe("element 2");
  expect(made).toEqual([1, 2, 2]);
});
