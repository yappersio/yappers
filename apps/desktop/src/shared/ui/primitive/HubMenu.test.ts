import { describe, expect, it } from "vitest";

import {
  clampContextMenuPosition,
  contentEditableUsesNativeContextMenu,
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

describe("native editor context menu", () => {
  it("preserves browser menus for every editable value except explicit false", () => {
    expect(contentEditableUsesNativeContextMenu("")).toBe(true);
    expect(contentEditableUsesNativeContextMenu("true")).toBe(true);
    expect(contentEditableUsesNativeContextMenu("plaintext-only")).toBe(true);
    expect(contentEditableUsesNativeContextMenu("FALSE")).toBe(false);
    expect(contentEditableUsesNativeContextMenu(null)).toBe(false);
  });
});
