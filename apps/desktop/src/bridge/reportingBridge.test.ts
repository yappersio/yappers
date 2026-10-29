import { expect, it } from "vitest";
import { parseReportFacts, parseReports } from "./reportingBridge";
it("accepts only device-bound notification metadata, excluding private report payloads", () => {
  const page = {
    accountId: "a",
    spaceId: "b",
    rows: [{ reportId: "ab".repeat(32), createdAtMs: 1000, state: "open" }],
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
