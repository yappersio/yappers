import { beforeEach, expect, it, vi } from "vitest";
import { composeReportEmail, parseReportFacts, parseReports } from "./reportingBridge";
import { invoke } from "@tauri-apps/api/core";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => {
  vi.mocked(invoke).mockReset();
});
it("accepts only device-bound notification metadata, excluding private report payloads", () => {
  const page = {
    accountId: "a",
    spaceId: "b",
    rows: [{ reportId: "ab".repeat(32), createdAtMs: 1000, state: 0 }],
    nextCursor: null,
  };
  expect(parseReportFacts(page, "a", "b")).toEqual(page);
  expect(() =>
    parseReportFacts({ ...page, rows: [{ ...page.rows[0], note: "private" }] }, "a", "b"),
  ).toThrow();
  expect(() => parseReportFacts(page, "other", "b")).toThrow();
});
it("binds private report reads to the captured account and Space", () => {
  const page = { accountId: "a", spaceId: "b", rows: [], nextCursor: null };
  expect(parseReports(page, "a", "b")).toEqual(page);
  expect(() => parseReports(page, "other", "b")).toThrow();
  expect(() => parseReports({ ...page, rows: Array(51).fill({}) }, "a", "b")).toThrow();
});
it("only composes the fixed abuse recipient, preserving opener failures for copy fallback", async () => {
  await expect(
    composeReportEmail("mailto:attacker@example.test?subject=x&body=y"),
  ).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
  await expect(
    composeReportEmail("mailto:abuse@yappers.io?subject=x&body=y&cc=attacker@example.test"),
  ).rejects.toThrow();
  await expect(
    composeReportEmail("mailto:abuse@yappers.io?subject=x%0Abcc%3Aattacker&body=y"),
  ).rejects.toThrow();
  vi.mocked(invoke).mockRejectedValue(new Error("no mail client"));
  await expect(composeReportEmail("mailto:abuse@yappers.io?subject=x&body=y")).rejects.toThrow(
    "no mail client",
  );
});
