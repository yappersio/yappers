import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { saveLogs, saveRecoveryWords } from "./saveFilesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

const REPORT = "Yappers diagnostics\nRead at 2026-09-30T12:34:56.000Z\n";
/** A made-up phrase: nothing here belongs to an account. */
const WORDS = "one two three four five six seven eight nine ten eleven twelve";

describe("saveLogs", () => {
  it("hands the report to save_logs and answers where the file went", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:\\Users\\deniz\\hub-logs.txt" });
    await expect(saveLogs(REPORT)).resolves.toEqual({
      destination: "C:\\Users\\deniz\\hub-logs.txt",
    });
    expect(invoke).toHaveBeenCalledWith("save_logs", { diagnostics: REPORT });
  });

  it("answers null when the user cancelled the dialog", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(saveLogs(REPORT)).resolves.toBeNull();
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
    await expect(saveLogs(REPORT)).rejects.toThrow();
  });

  it("passes a command refusal through untouched, for the caller to word", async () => {
    const refusal = { code: "save_file_busy" };
    vi.mocked(invoke).mockRejectedValue(refusal);
    await expect(saveLogs(REPORT)).rejects.toEqual(refusal);
  });
});

describe("saveRecoveryWords", () => {
  it("hands the words and the warning to save_recovery_words and answers where the file went", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "/home/deniz/hub-recovery-words.txt" });
    await expect(saveRecoveryWords(WORDS, "Keep this file safe.")).resolves.toEqual({
      destination: "/home/deniz/hub-recovery-words.txt",
    });
    const [command, args] = vi.mocked(invoke).mock.calls[0] ?? [];
    expect(command).toBe("save_recovery_words");
    // The words are compared, never printed by a failing assertion.
    expect((args as { words: string }).words === WORDS).toBe(true);
    expect((args as { header: string }).header).toBe("Keep this file safe.");
  });

  it("answers null when the user cancelled the dialog", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(saveRecoveryWords(WORDS, "Keep this file safe.")).resolves.toBeNull();
  });

  it("does not ask the desktop to save nothing", async () => {
    await expect(saveRecoveryWords("", "Keep this file safe.")).rejects.toThrow("words is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("names no word when it fails", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: 7 });
    const failure = await saveRecoveryWords(WORDS, "Header").catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(Error);
    expect(String((failure as Error).message).includes("seven")).toBe(false);
    vi.mocked(invoke).mockRejectedValue({ code: "recovery_words_invalid" });
    await expect(saveRecoveryWords(WORDS, "Header")).rejects.toEqual({
      code: "recovery_words_invalid",
    });
  });
});
