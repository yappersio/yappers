import { describe, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";

import { getReceiptSettings, parseReceiptSettings, setReceiptSettings } from "./receiptSettingsBridge";

describe("the receipt settings boundary", () => {
  it("takes exactly the account's read receipt choice", () => {
    expect(parseReceiptSettings({ readReceipts: true })).toEqual({ readReceipts: true });
    expect(parseReceiptSettings({ readReceipts: false })).toEqual({ readReceipts: false });
    for (const value of [null, {}, { readReceipts: true, extra: 1 }, { readReceipts: "yes" }]) {
      expect(() => parseReceiptSettings(value)).toThrow();
    }
  });

  it("reads and writes through its own commands and checks the saved answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ readReceipts: false });
    expect(await getReceiptSettings()).toEqual({ readReceipts: false });
    expect(invoke).toHaveBeenLastCalledWith("get_receipt_settings");
    expect(await setReceiptSettings(false)).toEqual({ readReceipts: false });
    expect(invoke).toHaveBeenLastCalledWith("set_receipt_settings", { readReceipts: false });
    await expect(setReceiptSettings(true)).rejects.toThrow();
  });
});
