import { describe, expect, it } from "vitest";

import { BUILD_VERSION } from "./buildInfo";

describe("build version", () => {
  it("is the desktop package's semantic version", () => {
    expect(BUILD_VERSION).toMatch(/^\d+\.\d+\.\d+/);
  });
});
