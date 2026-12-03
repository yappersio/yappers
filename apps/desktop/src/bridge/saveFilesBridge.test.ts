import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { saveViaAndroidPicker } from "../mobile/androidAttachmentActions";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { saveLogs, saveRecoveryWords, saveStickerPack } from "./saveFilesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("../shared/platform/mobileRuntime", () => ({
  isMobileRuntime: vi.fn(() => false),
}));
vi.mock("../mobile/androidAttachmentActions", () => ({
  saveViaAndroidPicker: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(isMobileRuntime).mockReturnValue(false);
  vi.mocked(saveViaAndroidPicker).mockReset();
});

const REPORT = "Yappers diagnostics\nRead at 2026-09-30T12:34:56.000Z\n";
/** A made-up phrase: nothing here belongs to an account. */
const WORDS = "one two three four five six seven eight nine ten eleven twelve";

describe("saveLogs", () => {
  it("hands the report to save_logs and answers where the file went", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\Users\\deniz\\hub-logs.txt" });
    await expect(saveLogs(REPORT, "Text")).resolves.toEqual({
      destination: "C:\\Users\\deniz\\hub-logs.txt",
    });
    expect(invoke).toHaveBeenCalledWith("save_logs", { diagnostics: REPORT, filterName: "Text" });
  });

  it("answers null when the user cancelled the dialog", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(saveLogs(REPORT, "Text")).resolves.toBeNull();
  });

  it.each([
    ["an empty destination", { destination: "" }],
    ["no destination", {}],
    ["a destination that is not text", { destination: 3 }],
    ["a key it does not know", { destination: "out.txt", written: 12 }],
    ["something that is not an object", "out.txt"],
    ["a list", []],
  ])("rejects %s", async (_, answer) => {
    vi.mocked(invoke).mockResolvedValue(answer);
    await expect(saveLogs(REPORT, "Text")).rejects.toThrow();
  });

  it("passes a command refusal through untouched, for the caller to word", async () => {
    const refusal = { code: "save_file_busy" };
    vi.mocked(invoke).mockRejectedValue(refusal);
    await expect(saveLogs(REPORT, "Text")).rejects.toEqual(refusal);
  });
});

describe("saveRecoveryWords", () => {
  it("hands the words and the warning to save_recovery_words and answers where the file went", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "/home/deniz/hub-recovery-words.txt" });
    await expect(saveRecoveryWords(WORDS, "Keep this file safe.", "Text")).resolves.toEqual({
      destination: "/home/deniz/hub-recovery-words.txt",
    });
    const [command, args] = vi.mocked(invoke).mock.calls[0] ?? [];
    expect(command).toBe("save_recovery_words");
    // The words are compared, never printed by a failing assertion.
    expect((args as { words: string }).words === WORDS).toBe(true);
    expect((args as { header: string }).header).toBe("Keep this file safe.");
    expect((args as { filterName: string }).filterName).toBe("Text");
  });

  it("answers null when the user cancelled the dialog", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(saveRecoveryWords(WORDS, "Keep this file safe.", "Text")).resolves.toBeNull();
  });

  it("does not ask the desktop to save nothing", async () => {
    await expect(saveRecoveryWords("", "Keep this file safe.", "Text")).rejects.toThrow("words is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("names no word when it fails", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: 7 });
    const failure = await saveRecoveryWords(WORDS, "Header", "Text").catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(Error);
    expect(String((failure as Error).message).includes("seven")).toBe(false);
    vi.mocked(invoke).mockRejectedValue({ code: "recovery_words_invalid" });
    await expect(saveRecoveryWords(WORDS, "Header", "Text")).rejects.toEqual({
      code: "recovery_words_invalid",
    });
  });
});

describe("saveStickerPack", () => {
  const ZIP = Uint8Array.from([0x50, 0x4b, 0x03, 0x04]);

  it("hands the zip to the desktop save dialog with the pack id", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\Users\\deniz\\party.zip" });
    await expect(saveStickerPack(ZIP, "party")).resolves.toEqual({ destination: "C:\\Users\\deniz\\party.zip" });
    expect(invoke).toHaveBeenCalledWith("save_sticker_pack", ZIP, {
      headers: { "x-yappers-pack-id": "party" },
    });
  });

  it("stages the zip for the mobile system picker", async () => {
    vi.mocked(isMobileRuntime).mockReturnValue(true);
    vi.mocked(invoke).mockResolvedValue({ destination: "/cache/mobile-exports/x/party.zip" });
    vi.mocked(saveViaAndroidPicker).mockImplementation(async (_fileName, _mediaType, stage) => {
      const receipt = await stage();
      return receipt === null ? null : { receipt, name: "party.zip" };
    });
    await expect(saveStickerPack(ZIP, "party")).resolves.toEqual({ destination: "party.zip" });
    expect(saveViaAndroidPicker).toHaveBeenCalledWith("party.zip", "application/zip", expect.any(Function));
    expect(invoke).toHaveBeenCalledWith("save_sticker_pack", {
      bytes: [0x50, 0x4b, 0x03, 0x04],
      packId: "party",
    });
  });
});
