import { describe, expect, it } from "vitest";

import { previewRetryDelay } from "./previewRetry";

describe("preview retry schedule (#201)", () => {
  it("waits a little longer after each blank preview, then gives up", () => {
    const waits = [0, 1, 2, 3].map(previewRetryDelay);
    expect(waits).toEqual([300, 900, 2_000, 4_000]);
    expect(waits.every((wait, index) => index === 0 || wait! > waits[index - 1]!)).toBe(true);
    expect(previewRetryDelay(4)).toBeNull();
    expect(previewRetryDelay(99)).toBeNull();
  });
});
