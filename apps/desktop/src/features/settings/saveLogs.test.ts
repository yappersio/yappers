import { afterEach, describe, expect, it, vi } from "vitest";

import type { SavedFile } from "../../bridge/saveFilesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { runSaveLogs, saveLogsNotice } from "./saveLogs";
import { requestAndroidNative } from "../../shared/platform/androidNative";
import { invoke } from "@tauri-apps/api/core";
import { runExportLogs } from "./saveLogs";

vi.mock("../../shared/platform/androidNative", () => ({ requestAndroidNative: vi.fn() }));
afterEach(() => { vi.unstubAllGlobals(); vi.mocked(requestAndroidNative).mockReset(); vi.mocked(invoke).mockReset(); });

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const REPORT = "Yappers diagnostics\nRead at 2026-09-30T12:34:56.000Z\n";
type Save = (report: string, filterName: string) => Promise<SavedFile | null>;
const CODES = [
  "save_file_busy",
  "save_file_write_failed",
  "save_file_unavailable",
  "save_logs_diagnostics_too_large",
];

describe("ZIP log export", () => {
  const input = { look: "sky-dark", locale: "en" } as const;
  it("sends only look and locale to the archive command", async () => {
    vi.mocked(invoke).mockResolvedValue({ destination: "C:/logs/test.zip" });
    await expect(runExportLogs(input, "ZIP archive")).resolves.toEqual({ kind: "saved", destination: "C:/logs/test.zip" });
    expect(invoke).toHaveBeenCalledExactlyOnceWith("export_logs", { input, filterName: "ZIP archive" });
  });
  it("leaves a cancelled native save quiet", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(runExportLogs(input, "ZIP archive")).resolves.toEqual({ kind: "cancelled" });
  });
  it("surfaces archive write errors through the existing toast copy", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "save_file_write_failed" });
    const result = await runExportLogs(input, "ZIP archive");
    expect(result).toEqual({ kind: "failed", code: "save_file_write_failed" });
    expect(saveLogsNotice(result, enCatalog.diagnostics)).toMatchObject({ tone: "danger" });
  });
  it("shares an Android archive as application/zip", async () => {
    vi.stubGlobal("navigator", { userAgent: "Android" });
    vi.mocked(invoke).mockResolvedValue({ destination: "/cache/log.zip" });
    vi.mocked(requestAndroidNative).mockResolvedValue({ destination: "share-sheet" });
    await expect(runExportLogs(input, "ZIP archive")).resolves.toEqual({ kind: "shared" });
    expect(requestAndroidNative).toHaveBeenCalledExactlyOnceWith("files.share", { path: "/cache/log.zip", mime: "application/zip" });
  });
  it("waits for iOS sharing and discards a cancelled archive without success", async () => {
    vi.stubGlobal("navigator", { userAgent: "iPhone" });
    vi.mocked(invoke).mockResolvedValue({ destination: "/cache/log.zip" });
    vi.mocked(requestAndroidNative).mockResolvedValueOnce({ requestId: "share" })
      .mockResolvedValueOnce({ destination: null }).mockResolvedValueOnce({});
    await expect(runExportLogs(input, "ZIP archive")).resolves.toEqual({ kind: "cancelled" });
    expect(requestAndroidNative).toHaveBeenNthCalledWith(2, "files.save", { requestId: "share", path: "/cache/log.zip" });
    expect(requestAndroidNative).toHaveBeenLastCalledWith("files.discard", { requestId: "share", path: "/cache/log.zip" });
  });
});

describe("runSaveLogs (test round 1, T26)", () => {
  it("shares staged iOS logs and discards the private copy after completion", async () => {
    vi.stubGlobal("navigator", { userAgent: "iPhone" });
    vi.mocked(requestAndroidNative).mockResolvedValueOnce({ requestId: "share" })
      .mockResolvedValueOnce({ destination: "share-sheet" }).mockResolvedValueOnce({});
    await expect(runSaveLogs(async () => REPORT, "Text", async () => ({ destination: "/cache/log.txt" })))
      .resolves.toEqual({ kind: "shared" });
    expect(requestAndroidNative).toHaveBeenNthCalledWith(2, "files.save", { requestId: "share", path: "/cache/log.txt" });
    expect(requestAndroidNative).toHaveBeenLastCalledWith("files.discard", { requestId: "share", path: "/cache/log.txt" });
  });

  it("surfaces an iOS share failure and still discards the private copy", async () => {
    vi.stubGlobal("navigator", { userAgent: "iPhone" });
    vi.mocked(requestAndroidNative).mockResolvedValueOnce({ requestId: "share" })
      .mockRejectedValueOnce({ code: "mobile_file_save_failed" }).mockResolvedValueOnce({});
    await expect(runSaveLogs(async () => REPORT, "Text", async () => ({ destination: "/cache/log.txt" })))
      .resolves.toEqual({ kind: "failed", code: "mobile_file_save_failed" });
    expect(requestAndroidNative).toHaveBeenLastCalledWith("files.discard", { requestId: "share", path: "/cache/log.txt" });
  });

  it("makes the report once and hands exactly it to the save dialog", async () => {
    const makeReport = vi.fn(async () => REPORT);
    const save = vi.fn<Save>(async () => ({ destination: "C:\\logs\\hub-logs.txt" }));
    await expect(runSaveLogs(makeReport, "Text", save)).resolves.toEqual({
      kind: "saved",
      destination: "C:\\logs\\hub-logs.txt",
    });
    expect(makeReport).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledWith(REPORT, "Text");
  });

  it("makes a fresh report for every run, so the file is never older than the click", async () => {
    let reading = 0;
    const makeReport = async () => `reading ${++reading}`;
    const save = vi.fn<Save>(async () => null);
    await runSaveLogs(makeReport, "Text", save);
    await runSaveLogs(makeReport, "Text", save);
    expect(save.mock.calls.map(([report]) => report)).toEqual(["reading 1", "reading 2"]);
  });

  it("says nothing was saved when the user cancelled the dialog", async () => {
    await expect(runSaveLogs(async () => REPORT, "Text", async () => null)).resolves.toEqual({
      kind: "cancelled",
    });
  });

  it("turns a refusal into its code, and never throws", async () => {
    const refuse = (code: string) => async () => {
      throw { code };
    };
    for (const code of CODES) {
      await expect(runSaveLogs(async () => REPORT, "Text", refuse(code))).resolves.toEqual({
        kind: "failed",
        code,
      });
    }
    // Something that is not a refusal is an unreachable backend.
    await expect(
      runSaveLogs(async () => REPORT, "Text", async () => {
        throw new Error("boom");
      }),
    ).resolves.toEqual({ kind: "failed", code: "backend_unavailable" });
  });

  it("fails on its own when the report cannot be made, without opening the dialog", async () => {
    const save = vi.fn<Save>(async () => null);
    const result = await runSaveLogs(async () => {
      throw new Error("no report");
    }, "Text", save);
    expect(result).toEqual({ kind: "failed", code: "backend_unavailable" });
    expect(save).not.toHaveBeenCalled();
  });
});

describe("saveLogsNotice", () => {
  const catalogs = [
    ["English", enCatalog.diagnostics],
    ["Turkish", trCatalog.diagnostics],
  ] as const;

  it.each(catalogs)("names the file in %s when it was saved", (_, text) => {
    const notice = saveLogsNotice({ kind: "saved", destination: "D:\\Reports\\hub-logs.txt" }, text);
    expect(notice).toMatchObject({ tone: "positive" });
    expect(notice?.title).toContain("D:\\Reports\\hub-logs.txt");
  });

  it.each(catalogs)("says nothing in %s after a cancel", (_, text) => {
    expect(saveLogsNotice({ kind: "cancelled" }, text)).toBeNull();
  });

  it.each(catalogs)("says why it failed in plain words in %s", (_, text) => {
    const titles = new Set<string>();
    for (const code of [...CODES, "something_unheard_of", "backend_unavailable"]) {
      const notice = saveLogsNotice({ kind: "failed", code }, text);
      expect(notice).toMatchObject({ tone: "danger" });
      if (CODES.includes(code)) expect(notice?.title).not.toContain(code);
      else expect(notice?.title).toContain(code);
      titles.add(notice?.title ?? "");
    }
    // Unknown failures share the message, but keep their distinct detail codes.
    expect(titles.size).toBe(CODES.length + 2);
  });

  it("tells a full disk or a locked folder to pick another place", () => {
    const write = saveLogsNotice({ kind: "failed", code: "save_file_write_failed" }, enCatalog.diagnostics);
    expect(write?.title).toBe(
      "Couldn't write the file. Pick a place you can save to, such as your Documents folder.",
    );
    const busy = saveLogsNotice({ kind: "failed", code: "save_file_busy" }, enCatalog.diagnostics);
    expect(busy?.title).toBe("A save window is already open. Finish it, then try again.");
  });
});
