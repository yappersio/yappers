import { describe, expect, it, vi } from "vitest";

import type { SavedFile } from "../../bridge/saveFilesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { runSaveWords, saveWordsStatus } from "./recoveryWordsSave";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// A made-up phrase: assertions compare it and answer true or false, so a failing test never prints it.
const WORDS = "one two three four five six seven eight nine ten eleven twelve";
const HEADER = "Keep this file safe.";
type Save = (words: string, header: string, filterName: string) => Promise<SavedFile | null>;
const CODES = [
  "save_file_busy",
  "save_file_write_failed",
  "save_file_unavailable",
  "recovery_words_invalid",
];

describe("runSaveWords (test round 1, J)", () => {
  it("hands the words and the warning to the save dialog and answers where the file went", async () => {
    const save = vi.fn<Save>(async () => ({ destination: "/home/deniz/hub-recovery-words.txt" }));
    await expect(runSaveWords(WORDS, HEADER, "Text", save)).resolves.toEqual({
      kind: "saved",
      destination: "/home/deniz/hub-recovery-words.txt",
    });
    const [words, header, filterName] = save.mock.calls[0] ?? [];
    expect(words === WORDS).toBe(true);
    expect(header).toBe(HEADER);
    expect(filterName).toBe("Text");
  });

  it("says nothing was saved when the user cancelled the dialog", async () => {
    await expect(runSaveWords(WORDS, HEADER, "Text", async () => null)).resolves.toEqual({ kind: "cancelled" });
  });

  it("turns a refusal into its code, and never throws", async () => {
    for (const code of CODES) {
      const refuse: Save = async () => {
        throw { code };
      };
      await expect(runSaveWords(WORDS, HEADER, "Text", refuse)).resolves.toEqual({ kind: "failed", code });
    }
    const broken: Save = async () => {
      throw new Error("boom");
    };
    await expect(runSaveWords(WORDS, HEADER, "Text", broken)).resolves.toEqual({
      kind: "failed",
      code: "backend_unavailable",
    });
  });

  it("never carries the words in its answer, whatever happens", async () => {
    const failing: Save = async () => {
      throw { code: "save_file_write_failed", detail: WORDS };
    };
    const results = [
      await runSaveWords(WORDS, HEADER, "Text", failing),
      await runSaveWords(WORDS, HEADER, "Text", async () => ({ destination: "out.txt" })),
      await runSaveWords(WORDS, HEADER, "Text", async () => null),
    ];
    expect(JSON.stringify(results).includes("seven")).toBe(false);
  });
});

describe("saveWordsStatus", () => {
  const catalogs = [
    ["English", enCatalog.recovery],
    ["Turkish", trCatalog.recovery],
  ] as const;

  it.each(catalogs)("names the file in %s when it was saved, as a success", (_, text) => {
    const status = saveWordsStatus({ kind: "saved", destination: "D:\\Keys\\hub-recovery-words.txt" }, text);
    expect(status?.tone).toBe("success");
    expect(status?.text).toContain("D:\\Keys\\hub-recovery-words.txt");
  });

  it.each(catalogs)("says nothing in %s after a cancel", (_, text) => {
    expect(saveWordsStatus({ kind: "cancelled" }, text)).toBeNull();
  });

  it.each(catalogs)("says why it failed in plain words in %s, as an error", (_, text) => {
    const lines = new Set<string>();
    for (const code of [...CODES, "something_unheard_of", "backend_unavailable"]) {
      const status = saveWordsStatus({ kind: "failed", code }, text);
      expect(status?.tone).toBe("error");
      if (CODES.includes(code)) expect(status?.text).not.toContain(code);
        else expect(status?.text).toContain(code);
      lines.add(status?.text ?? "");
    }
    // Unknown failures share one message with distinct copyable detail codes.
    expect(lines.size).toBe(CODES.length + 2);
  });

  it("asks a person to keep the saved file offline", () => {
    const status = saveWordsStatus({ kind: "saved", destination: "a.txt" }, enCatalog.recovery);
    expect(status?.text).toBe("Saved to a.txt. Keep the file offline.");
  });

  it("has a header in both languages that warns, and that the desktop can take", () => {
    for (const text of [enCatalog.recovery, trCatalog.recovery]) {
      expect(text.wordsFileHeader.length).toBeGreaterThan(40);
      // The desktop takes a header of at most 2 KiB (`MAX_HEADER_BYTES`).
      expect(new TextEncoder().encode(text.wordsFileHeader).length).toBeLessThan(2 * 1024);
    }
    expect(enCatalog.recovery.wordsFileHeader).toContain("never share it");
  });
});
