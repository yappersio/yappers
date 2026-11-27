import { describe, expect, it } from "vitest";

import { stageEscapeLeavesFullscreen } from "./StreamStage";

const escape = { key: "Escape", defaultPrevented: false };

describe("Escape on a full-screen stage", () => {
  it("leaves full screen when nothing above it took the key", () => {
    expect(stageEscapeLeavesFullscreen(escape, 0)).toBe(true);
  });

  it("lets an open layer close first", () => {
    expect(stageEscapeLeavesFullscreen(escape, 1)).toBe(false);
    expect(stageEscapeLeavesFullscreen({ ...escape, defaultPrevented: true }, 0)).toBe(false);
  });

  it("ignores every other key", () => {
    expect(stageEscapeLeavesFullscreen({ ...escape, key: "Enter" }, 0)).toBe(false);
  });
});
