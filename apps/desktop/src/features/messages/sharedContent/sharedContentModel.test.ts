import { describe, expect, it } from "vitest";

import { linkHost, linkRest, sharedRowMatches, visibleSharedRows, type SharedRow } from "./sharedContentModel";

const file = (fileName: string): SharedRow<null> => ({
  kind: "file",
  key: fileName,
  createdAtMs: 1,
  fileName,
  mediaType: "application/pdf",
  sizeBytes: 10,
  origin: null,
});
const link = (url: string): SharedRow<null> => ({ kind: "link", key: url, createdAtMs: 1, url, origin: null });

describe("sharedRowMatches", () => {
  it("matches every row for a blank query", () => {
    expect(sharedRowMatches(file("a.pdf"), "")).toBe(true);
    expect(sharedRowMatches(link("https://a.example"), "   ")).toBe(true);
  });

  it("searches a file's name, not its type", () => {
    expect(sharedRowMatches(file("Kamakura-Plan.PDF"), "plan")).toBe(true);
    expect(sharedRowMatches(file("Kamakura-Plan.PDF"), "application")).toBe(false);
  });

  it("folds case and accents, and the Turkish dotless i", () => {
    expect(sharedRowMatches(file("Ozgecmis-\u{130}stanbul.pdf"), "istanbul")).toBe(true);
    expect(sharedRowMatches(file("kilic.png"), "k\u{131}l\u{131}\u{e7}")).toBe(true);
    expect(sharedRowMatches(file("caf\u{e9}.txt"), "CAFE")).toBe(true);
  });

  it("searches a link's address", () => {
    expect(sharedRowMatches(link("https://docs.example.com/guide?page=2"), "GUIDE")).toBe(true);
    expect(sharedRowMatches(link("https://docs.example.com/guide"), "video")).toBe(false);
  });
});

describe("visibleSharedRows", () => {
  it("keeps the order and filters", () => {
    const rows = [file("b.pdf"), file("a.txt"), file("c.pdf")];
    expect(visibleSharedRows(rows, ".pdf").map((row) => row.key)).toEqual(["b.pdf", "c.pdf"]);
    expect(visibleSharedRows(rows, "").map((row) => row.key)).toEqual(["b.pdf", "a.txt", "c.pdf"]);
  });
});

describe("linkHost and linkRest", () => {
  it("splits an address into its host and the rest", () => {
    expect(linkHost("https://docs.example.com/guide/a?x=1#top")).toBe("docs.example.com");
    expect(linkRest("https://docs.example.com/guide/a?x=1#top")).toBe("/guide/a?x=1#top");
  });

  it("gives a bare host no rest, and an unparsable address back as the host", () => {
    expect(linkRest("https://example.com/")).toBe("");
    expect(linkRest("https://example.com")).toBe("");
    expect(linkHost("https://[bad")).toBe("https://[bad");
    expect(linkRest("https://[bad")).toBe("");
  });
});
