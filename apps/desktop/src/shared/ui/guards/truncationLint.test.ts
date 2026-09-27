import { describe, expect, it } from "vitest";

import type { DirectoryReader } from "./nativeControls";
import {
  formatTruncationHits,
  scanCssForClippedDisplayType,
  scanDirectoryForClippedDisplayType,
} from "./truncationLint";

describe("scanCssForClippedDisplayType", () => {
  it("flags a tight unitless line-height combined with overflow: hidden", () => {
    const css = `.x [data-part="name"] { font: 700 33px/0.9 var(--hub-font-display); overflow: hidden; }`;
    const hits = scanCssForClippedDisplayType(css, "f.css");
    expect(hits).toEqual([{ file: "f.css", line: 1, selector: '.x [data-part="name"]', ratio: 0.9 }]);
  });

  it("flags a tight pixel line-height, computed as a ratio to the font size", () => {
    // 28px font / 32px line-height clips the same way 0.875 would: below 1.15.
    const css = `.x [data-part="name"] { font: 700 28px/32px var(--hub-font-display); overflow: hidden; }`;
    expect(scanCssForClippedDisplayType(css, "f.css")).toEqual([
      { file: "f.css", line: 1, selector: '.x [data-part="name"]', ratio: 32 / 28 },
    ]);
  });

  it("never flags a line-height at or above 1.15, even with overflow hidden", () => {
    const css = `.x [data-part="name"] { font: 700 19px/24px var(--hub-font-display); overflow: hidden; }`;
    expect(scanCssForClippedDisplayType(css, "f.css")).toEqual([]);
  });

  it("never flags a tight line-height that never clips: no overflow means no clip box", () => {
    const css = `.x [data-part="tag"] { font: 500 9.5px/1 var(--hub-font-mono); letter-spacing: 0.12em; }`;
    expect(scanCssForClippedDisplayType(css, "f.css")).toEqual([]);
  });

  it("never flags a rule that already compensates with padding-block", () => {
    const css = [
      '.x [data-part="name"] {',
      "  font: 700 10.5px/1.05 var(--hub-font-display);",
      "  overflow: hidden;",
      "  padding-block: 0.14em;",
      "  margin-block: -0.14em;",
      "}",
    ].join("\n");
    expect(scanCssForClippedDisplayType(css, "f.css")).toEqual([]);
  });

  it("reports the tightest of several font declarations sharing one rule", () => {
    const css = [
      '.x [data-part="name"] {',
      "  font: 700 15px/1.3 var(--hub-font-display);",
      "}",
      '.x [data-part="name"][data-compact] {',
      "  font: 700 15px/1.05 var(--hub-font-display);",
      "  overflow: hidden;",
      "}",
    ].join("\n");
    const hits = scanCssForClippedDisplayType(css, "f.css");
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({ selector: '.x [data-part="name"][data-compact]', ratio: 1.05 });
  });

  it("scans a rule nested in an @media query, and does not report the query itself", () => {
    const css = [
      "@media (prefers-reduced-motion: reduce) {",
      '  .x [data-part="name"] { font: 700 20px/1 var(--hub-font-display); overflow: hidden; }',
      "}",
    ].join("\n");
    const hits = scanCssForClippedDisplayType(css, "f.css");
    expect(hits).toEqual([{ file: "f.css", line: 2, selector: '.x [data-part="name"]', ratio: 1 }]);
  });

  it("ignores a font declaration inside a comment", () => {
    const css = [
      "/* font: 700 20px/0.9 var(--hub-font-display); overflow: hidden; */",
      '.x [data-part="name"] { color: red; }',
    ].join("\n");
    expect(scanCssForClippedDisplayType(css, "f.css")).toEqual([]);
  });

  it("keeps line numbers accurate for a rule after a multi-line comment", () => {
    const css = [
      "/*",
      "line 2",
      "line 3",
      "*/",
      '.x [data-part="name"] {',
      "  font: 700 20px/1 var(--hub-font-display);",
      "  overflow: hidden;",
      "}",
    ].join("\n");
    const hits = scanCssForClippedDisplayType(css, "f.css");
    expect(hits).toEqual([{ file: "f.css", line: 5, selector: '.x [data-part="name"]', ratio: 1 }]);
  });
});

describe("scanDirectoryForClippedDisplayType / formatTruncationHits", () => {
  it("scans the .css files of a directory in name order and formats a readable report", () => {
    const hits = scanDirectoryForClippedDisplayType("/root", fakeReader());
    expect(formatTruncationHits(hits)).toEqual(['/root/a.css:1 [line-height 0.9] .x [data-part="name"]']);
  });
});

function fakeReader(): DirectoryReader {
  const files = new Map<string, string>([
    ["/root/a.css", '.x [data-part="name"] { font: 700 20px/0.9 var(--hub-font-display); overflow: hidden; }'],
    ["/root/b.ts", "// not a stylesheet, never scanned"],
  ]);
  return {
    readDir: () =>
      Array.from(files.keys()).map((full) => {
        const name = full.split("/").pop()!;
        return { name, isDirectory: () => false, isFile: () => true };
      }),
    readFile: (full) => files.get(full)!,
    join: (...parts) => parts.join("/"),
  };
}

// Node's file reader, typed locally (the desktop app has no Node type
// definitions; the same dynamic-import pattern as guards/nativeControls.test.ts,
// tokenParity.test.ts and bootParity.test.ts, which read real files from disk
// the same way).
const nodeFs: string = "node:fs";
const { readdirSync, readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readdirSync(dir: string, options: { withFileTypes: true }): { name: string; isDirectory(): boolean; isFile(): boolean }[];
  readFileSync(file: string, encoding: "utf8"): string;
};

/** A file: URL's filesystem path, Windows drive letters included ("C:/Users/..."). */
function urlToPath(url: URL): string {
  const decoded = decodeURIComponent(url.pathname);
  return /^\/[A-Za-z]:\//u.test(decoded) ? decoded.slice(1) : decoded;
}

describe("scanDirectoryForClippedDisplayType over the real pack skins", () => {
  it("finds no unguarded clipped-diacritic rule in styles/skins today", () => {
    const root = urlToPath(new URL("../../../styles/skins", import.meta.url));
    const reader: DirectoryReader = {
      readDir: (dir) =>
        readdirSync(dir, { withFileTypes: true }).map((entry) => ({
          name: entry.name,
          isDirectory: () => entry.isDirectory(),
          isFile: () => entry.isFile(),
        })),
      readFile: (file) => readFileSync(file, "utf8"),
      join: (...parts) => parts.join("/"),
    };
    const hits = scanDirectoryForClippedDisplayType(root, reader);
    // A hit here is a real, unguarded diacritic clip risk in a pack skin --
    // surfaced as a readable failure message (file, line, selector and the
    // offending ratio) rather than silently skipped.
    expect(formatTruncationHits(hits)).toEqual([]);
  });
});
