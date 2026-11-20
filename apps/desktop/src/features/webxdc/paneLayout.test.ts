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
});
