import { beforeEach, expect, it, vi } from "vitest";
import { composeReportEmail, parseReports } from "./reportingBridge";
import { openUrl } from "@tauri-apps/plugin-opener";
vi.mock("@tauri-apps/plugin-opener",() => ({openUrl:vi.fn()}));
beforeEach(() => { vi.mocked(openUrl).mockReset(); });
it("binds private report reads to the captured account and Space",() => {
 const page={accountId:"a",spaceId:"b",rows:[],nextCursor:null};expect(parseReports(page,"a","b")).toEqual(page);expect(() => parseReports(page,"other","b")).toThrow();expect(() => parseReports({...page,rows:Array(51).fill({})},"a","b")).toThrow();
});
it("only composes the fixed abuse recipient, preserving opener failures for copy fallback",async () => {
 await expect(composeReportEmail("mailto:attacker@example.test?subject=x&body=y")).rejects.toThrow();expect(openUrl).not.toHaveBeenCalled();
 await expect(composeReportEmail("mailto:abuse@yappers.io?subject=x&body=y&cc=attacker@example.test")).rejects.toThrow();
 await expect(composeReportEmail("mailto:abuse@yappers.io?subject=x%0Abcc%3Aattacker&body=y")).rejects.toThrow();
 vi.mocked(openUrl).mockRejectedValue(new Error("no mail client"));await expect(composeReportEmail("mailto:abuse@yappers.io?subject=x&body=y")).rejects.toThrow("no mail client");
});
