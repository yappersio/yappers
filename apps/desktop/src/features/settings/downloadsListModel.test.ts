import { describe, expect, it } from "vitest";
import type { DownloadRow } from "../../bridge/downloadsBridge";
import { dropDownloadRow, mergeDownloadRows } from "./downloadsListModel";

const row = (key: string): DownloadRow => ({ key, target: { dm: ["a", "b", "c"] }, fileName: key, mediaType: "audio/wav",
  plaintextBytes: 1, sender: "x", location: "y", sentByYou: false, removable: true });

describe("download list rows", () => {
  it("appends a page in order and skips rows already held", () => {
    const held = [row("1"), row("2")];
    expect(mergeDownloadRows(held, [row("2"), row("3"), row("3"), row("4")]).map((item) => item.key)).toEqual(["1", "2", "3", "4"]);
  });
  it("keeps the same array when a page adds nothing", () => {
    const held = [row("1")];
    expect(mergeDownloadRows(held, [row("1")])).toBe(held);
    expect(mergeDownloadRows(held, [])).toBe(held);
  });
  it("drops one row in place and ignores an unknown key", () => {
    const held = [row("1"), row("2"), row("3")];
    expect(dropDownloadRow(held, "2").map((item) => item.key)).toEqual(["1", "3"]);
    expect(dropDownloadRow(held, "9")).toBe(held);
  });
});
