import { describe, expect, it } from "vitest";

import { paneLayout } from "./paneLayout";

describe("runner pane layout", () => {
  it("is a column of 40% of the stage, within its bounds", () => {
    expect(paneLayout(1140, 1440)).toEqual({ mode: "docked", width: 456 });
    expect(paneLayout(2400, 2560)).toEqual({ mode: "docked", width: 460 });
    expect(paneLayout(600, 900)).toEqual({ mode: "docked", width: 320 });
  });

  it("is a full-height sheet on a phone-sized window or without a stage", () => {
    expect(paneLayout(375, 375)).toEqual({ mode: "sheet" });
    expect(paneLayout(null, 1440)).toEqual({ mode: "sheet" });
  });

  it("is the stage with a chat strip when focused, and the window in full screen", () => {
    expect(paneLayout(1140, 1440, "focus", 342)).toEqual({ mode: "focus", chatWidth: 342 });
    expect(paneLayout(1140, 1440, "focus", 0)).toEqual({ mode: "focus", chatWidth: 0 });
    expect(paneLayout(1140, 1440, "full")).toEqual({ mode: "full" });
    // A phone is always the sheet, whatever was picked on a wide window.
    expect(paneLayout(375, 375, "focus", 300)).toEqual({ mode: "sheet" });
  });
});
