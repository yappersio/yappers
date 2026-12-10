import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { dataExportNotice, runDataExport } from "./dataExport";

const text = enCatalog.recovery;

describe("runDataExport", () => {
  it("answers the copy the desktop made", async () => {
    const result = { destination: "D:\\yappers-data-1", copied: 12, failed: 0 };
    expect(await runDataExport(async () => result)).toEqual({ kind: "exported", result });
  });

  it("says nothing when the picker was cancelled", async () => {
    const outcome = await runDataExport(async () => null);
    expect(outcome).toEqual({ kind: "cancelled" });
    expect(dataExportNotice(outcome, text)).toBeNull();
  });

  it("turns a refusal into its code and never throws", async () => {
    const run = vi.fn().mockRejectedValue({ code: "data_export_failed" });
    const outcome = await runDataExport(run);
    expect(outcome).toEqual({ kind: "failed", code: "data_export_failed" });
    expect(dataExportNotice(outcome, text)).toMatchObject({ tone: "danger" });
  });
});

describe("dataExportNotice", () => {
  it("names the folder, and warns when files were left out", () => {
    const whole = dataExportNotice(
      { kind: "exported", result: { destination: "D:\\x", copied: 3, failed: 0 } },
      text,
    );
    expect(whole).toMatchObject({ tone: "positive", title: "Copied to D:\\x." });
    const partial = dataExportNotice(
      { kind: "exported", result: { destination: "D:\\x", copied: 3, failed: 2 } },
      text,
    );
    expect(partial).toMatchObject({ tone: "danger" });
    expect(partial?.title).toContain("2 could not be read");
  });
});
