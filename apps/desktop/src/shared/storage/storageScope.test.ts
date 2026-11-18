import { describe, expect, it, vi } from "vitest";

// Every store reaches browser storage through `scopedStorage.ts`, so one
// account never reads another's keys or databases. This scan fails, naming
// file and line, on any other source file that names the browser's storage.

interface DirectoryEntry {
  name: string;
  isDirectory(): boolean;
}

const { readdirSync, readFileSync } = await vi.importActual<{
  readdirSync(path: URL, options: { withFileTypes: true }): DirectoryEntry[];
  readFileSync(path: URL, encoding: "utf8"): string;
}>("node:fs");

const SOURCE_ROOT = new URL("../../", import.meta.url);
const ALLOWED = new Set(["shared/storage/scopedStorage.ts"]);
const SOURCE_FILE = /\.(?:ts|tsx|js|mjs)$/;
const TEST_FILE = /\.test\.(?:ts|tsx|mjs)$/;
const BROWSER_STORAGE = /\b(?:localStorage|sessionStorage|indexedDB)\b/;

/** Every non-test source file under `src/`, as a path relative to it. */
function sourceFiles(directory = ""): string[] {
  return readdirSync(new URL(directory, SOURCE_ROOT), { withFileTypes: true }).flatMap((entry) => {
    const path = `${directory}${entry.name}`;
    if (entry.isDirectory()) return path === "test" ? [] : sourceFiles(`${path}/`);
    return SOURCE_FILE.test(entry.name) && !TEST_FILE.test(entry.name) ? [path] : [];
  });
}

/** `file:line` for every line of `source` that names the browser's storage. */
function browserStorageHits(file: string, source: string): string[] {
  return source.split("\n").flatMap((line, index) =>
    BROWSER_STORAGE.test(line) ? [`${file}:${index + 1}: ${line.trim()}`] : []);
}

describe("browser storage scope", () => {
  it("is reached only through the scoped storage module", () => {
    const files = sourceFiles();
    expect(files).toContain("shared/storage/scopedStorage.ts");
    const hits = files
      .filter((file) => !ALLOWED.has(file))
      .flatMap((file) => browserStorageHits(file, readFileSync(new URL(file, SOURCE_ROOT), "utf8")));
    expect(hits).toEqual([]);
  }, 30_000);

  it("names the file and line of a direct use", () => {
    const source = ["const a = 1;", "window.localStorage.getItem(\"k\");", "indexedDB.open(\"db\");"].join("\n");
    expect(browserStorageHits("x.ts", source)).toEqual([
      "x.ts:2: window.localStorage.getItem(\"k\");",
      "x.ts:3: indexedDB.open(\"db\");",
    ]);
    expect(browserStorageHits("x.ts", "accountStorage.getItem(\"k\");")).toEqual([]);
  });
});
