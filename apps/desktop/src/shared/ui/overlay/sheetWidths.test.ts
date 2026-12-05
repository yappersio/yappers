import { beforeEach, describe, expect, it } from "vitest";

import { rememberSheetWidth, sessionSheetWidth } from "./sheetWidths";

describe("sheetWidths", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    globalThis.localStorage = {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
    } as unknown as Storage;
  });

  it("remembers a chosen width on this device, per sheet id", () => {
    expect(sessionSheetWidth("sheet-a")).toBeNull();
    rememberSheetWidth("sheet-a", 480);
    expect(sessionSheetWidth("sheet-a")).toBe(480);
    expect(localStorage.getItem("hub.sheet-width.sheet-a")).toBe("480");
    expect(sessionSheetWidth("sheet-b")).toBeNull();
  });

  it("reads a width stored by an earlier run and ignores garbage", () => {
    localStorage.setItem("hub.sheet-width.sheet-c", "512");
    localStorage.setItem("hub.sheet-width.sheet-d", "wide");
    expect(sessionSheetWidth("sheet-c")).toBe(512);
    expect(sessionSheetWidth("sheet-d")).toBeNull();
    expect(sessionSheetWidth(undefined)).toBeNull();
  });
});
