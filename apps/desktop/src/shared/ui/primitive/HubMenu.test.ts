import { describe, expect, it } from "vitest";

import {
  clampContextMenuPosition,
  clampMenuAnchorPosition,
} from "./HubMenu";

describe("context menu viewport placement", () => {
  const viewport = { left: 0, top: 0, width: 320, height: 240 };
  const menu = { width: 160, height: 120 };

  it("keeps a menu inside the semantic viewport gutter", () => {
    expect(clampContextMenuPosition({ x: 300, y: 220 }, menu, viewport, 8)).toEqual({
      x: 152,
      y: 112,
    });
    expect(clampContextMenuPosition({ x: -20, y: -20 }, menu, viewport, 8)).toEqual({
      x: 8,
      y: 8,
    });
  });

  it("uses visual viewport offsets and pins oversized menus to its gutter", () => {
    expect(
      clampContextMenuPosition(
        { x: 1_000, y: 1_000 },
        { width: 500, height: 500 },
        { left: 40, top: 60, width: 320, height: 240 },
        8,
      ),
    ).toEqual({ x: 48, y: 68 });
  });
});

describe("menu trigger anchor placement", () => {
  const viewport = { left: 0, top: 0, width: 320, height: 240 };
  const menu = { width: 160, height: 120 };

  it("right-aligns below a trigger when the menu fits", () => {
    expect(
      clampMenuAnchorPosition(
        { left: 240, top: 20, right: 280, bottom: 56 },
        menu,
        viewport,
        8,
      ),
    ).toEqual({ x: 120, y: 64 });
  });

  it("flips above and clamps against offset viewport edges", () => {
    expect(
      clampMenuAnchorPosition(
        { left: 240, top: 200, right: 280, bottom: 232 },
        menu,
        viewport,
        8,
      ),
    ).toEqual({ x: 120, y: 72 });
    expect(
      clampMenuAnchorPosition(
        { left: 40, top: 70, right: 60, bottom: 90 },
        { width: 500, height: 500 },
        { left: 40, top: 60, width: 320, height: 240 },
        8,
      ),
    ).toEqual({ x: 48, y: 68 });
  });
});
