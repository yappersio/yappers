import { describe, expect, it } from "vitest";

import {
  clampDockedWidth,
  dockedWidthBounds,
  keyedDockedWidth,
  paneLayout,
  readDockedWidth,
  writeDockedWidth,
} from "./paneLayout";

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

  it("takes the width the person dragged the docked pane to, kept within the stage (owner bug 2026-12-04)", () => {
    expect(paneLayout(1140, 1440, "chat", 0, 600)).toEqual({ mode: "docked", width: 600 });
    // Never under the minimum, and always leaving the chat room beside it.
    expect(paneLayout(1140, 1440, "chat", 0, 100)).toEqual({ mode: "docked", width: 320 });
    expect(paneLayout(1140, 1440, "chat", 0, 5000)).toEqual({ mode: "docked", width: 780 });
    expect(dockedWidthBounds(1140)).toEqual({ min: 320, max: 780 });
    // A stage too narrow to give anything keeps the minimum.
    expect(clampDockedWidth(700, 500)).toBe(320);
    // A dragged width never changes focus, full screen or the phone's sheet.
    expect(paneLayout(1140, 1440, "focus", 342, 600)).toEqual({ mode: "focus", chatWidth: 342 });
    expect(paneLayout(1140, 1440, "full", 0, 600)).toEqual({ mode: "full" });
    expect(paneLayout(375, 375, "chat", 0, 600)).toEqual({ mode: "sheet" });
  });

  it("moves the handle with the keyboard: the start arrow widens, Home and End go to the bounds", () => {
    expect(keyedDockedWidth("ArrowLeft", 400, 1140, false)).toBe(416);
    expect(keyedDockedWidth("ArrowRight", 400, 1140, false)).toBe(384);
    expect(keyedDockedWidth("ArrowLeft", 400, 1140, true)).toBe(464);
    expect(keyedDockedWidth("Home", 400, 1140, false)).toBe(320);
    expect(keyedDockedWidth("End", 400, 1140, false)).toBe(780);
    expect(keyedDockedWidth("ArrowRight", 320, 1140, false)).toBe(320);
    expect(keyedDockedWidth("Enter", 400, 1140, false)).toBeNull();
    // Right to left, the start edge is on the right.
    expect(keyedDockedWidth("ArrowRight", 400, 1140, false, true)).toBe(416);
  });

  it("keeps the dragged width, and forgets it on a reset", () => {
    const held = new Map<string, string>();
    const store = {
      getItem: (key: string) => held.get(key) ?? null,
      setItem: (key: string, value: string) => void held.set(key, value),
      removeItem: (key: string) => void held.delete(key),
    };
    expect(readDockedWidth(store)).toBeNull();
    writeDockedWidth(store, 512.4);
    expect(readDockedWidth(store)).toBe(512);
    writeDockedWidth(store, null);
    expect(readDockedWidth(store)).toBeNull();
    expect(readDockedWidth(null)).toBeNull();
  });
});
