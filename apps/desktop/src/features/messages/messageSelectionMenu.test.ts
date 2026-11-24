import { describe, expect, it, vi } from "vitest";

import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";

import {
  COPY_SELECTION_ITEM_ID,
  selectedMessageText,
  withSelectedTextCopy,
} from "./messageSelectionMenu";

const messageMenu: HubMenuEntry[] = [
  { id: "pin", label: "Pin message", onSelect: vi.fn() },
  { id: "copy", label: "Copy text", onSelect: vi.fn() },
  { id: "info", label: "Message info", onSelect: vi.fn() },
];

describe("message text selection", () => {
  it("keeps the selected text exactly, including its outer spaces and line breaks", () => {
    const common = { nodeType: 1 };
    const row = {
      contains: (node: unknown) => node === common,
    } as unknown as Element;
    const selection = {
      isCollapsed: false,
      rangeCount: 1,
      toString: () => "  Ada's line\nsecond line  ",
      getRangeAt: () => ({ commonAncestorContainer: common }),
    } as unknown as Selection;

    expect(selectedMessageText(row, null, selection)).toBe("  Ada's line\nsecond line  ");
  });

  it("treats a collapsed or empty selection as none", () => {
    const row = { contains: () => true } as unknown as Element;
    const collapsed = {
      isCollapsed: true,
      rangeCount: 1,
      toString: () => "not used",
      getRangeAt: () => ({ commonAncestorContainer: {} }),
    } as unknown as Selection;
    const empty = {
      isCollapsed: false,
      rangeCount: 1,
      toString: () => "",
      getRangeAt: () => ({ commonAncestorContainer: {} }),
    } as unknown as Selection;

    expect(selectedMessageText(row, null, collapsed)).toBeNull();
    expect(selectedMessageText(row, null, empty)).toBeNull();
  });
});

describe("selected message text context menu", () => {
  it("shows Copy first and copies the exact selected text, then the message actions", () => {
    const write = vi.fn();

    const items = withSelectedTextCopy(messageMenu, "  Ada's line\nsecond line  ", "Copy", write);

    expect(items.map((item) => item.id)).toEqual([
      COPY_SELECTION_ITEM_ID,
      "pin",
      "copy",
      "info",
    ]);
    const first = items[0];
    expect(first).toMatchObject({ id: COPY_SELECTION_ITEM_ID, label: "Copy" });
    if ("onSelect" in first) first.onSelect();
    expect(write).toHaveBeenCalledOnce();
    expect(write).toHaveBeenCalledWith("  Ada's line\nsecond line  ");
    expect(items.slice(1)).toEqual(messageMenu);
  });

  it("shows the normal message menu when nothing is selected", () => {
    const write = vi.fn();

    expect(withSelectedTextCopy(messageMenu, null, "Copy", write)).toEqual(messageMenu);
    expect(withSelectedTextCopy(messageMenu, "", "Copy", write)).toEqual(messageMenu);
    expect(write).not.toHaveBeenCalled();
  });
});
