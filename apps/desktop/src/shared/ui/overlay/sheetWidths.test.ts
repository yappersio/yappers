import { beforeEach, describe, expect, it, vi } from "vitest";

const store = vi.hoisted(() => new Map<string, string>());
vi.mock("../../storage/scopedStorage", () => ({
  accountStorage: { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => void store.set(key, value) },
}));

import { rememberSheetWidth, sessionSheetWidth } from "./sheetWidths";

describe("sheetWidths", () => {
  beforeEach(() => {
    store.clear();
  });

  it("remembers a chosen width on this device, per sheet id", () => {
    expect(sessionSheetWidth("sheet-a")).toBeNull();
    rememberSheetWidth("sheet-a", 480);
    expect(sessionSheetWidth("sheet-a")).toBe(480);
    expect(store.get("hub.sheet-width.sheet-a")).toBe("480");
    expect(sessionSheetWidth("sheet-b")).toBeNull();
  });

  it("reads a width stored by an earlier run and ignores garbage", () => {
    store.set("hub.sheet-width.sheet-c", "512");
    store.set("hub.sheet-width.sheet-d", "wide");
    expect(sessionSheetWidth("sheet-c")).toBe(512);
    expect(sessionSheetWidth("sheet-d")).toBeNull();
    expect(sessionSheetWidth(undefined)).toBeNull();
  });
});
