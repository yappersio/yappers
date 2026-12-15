import { describe, expect, it } from "vitest";

import {
  formatNativeControlHits,
  scanDirectoryForNativeControls,
  scanSourceForNativeControls,
  type DirectoryReader,
} from "./nativeControls";

describe("scanSourceForNativeControls", () => {
  it("rejects native number types passed through house text fields", () => {
    expect(scanSourceForNativeControls('<HubTextField type="number" />', "features/form.tsx").map(hit => hit.rule)).toEqual(["native-number-input"]);
    expect(scanSourceForNativeControls('<HubNumberField value={1} min={0} max={5} />', "features/form.tsx")).toEqual([]);
  });

  it("flags a title attribute on a DOM host element", () => {
    const hits = scanSourceForNativeControls('<div title="hint">x</div>', "f.tsx");
    expect(hits.map((hit) => hit.rule)).toEqual(["title-attribute"]);
  });

  it("allows an iframe's title, its accessible name (#72)", () => {
    expect(scanSourceForNativeControls('<iframe title="Player" src="x" />', "f.tsx")).toEqual([]);
  });

  it("never flags a component prop named title, even on a component named Title", () => {
    const source = [
      '<HubDialog title={title} subtitle="s">',
      '  <Section title="Colour tokens" />',
      '  <Title title="also fine" />',
      "</HubDialog>",
    ].join("\n");
    expect(scanSourceForNativeControls(source, "f.tsx")).toEqual([]);
  });

  it("flags <dialog>, .showModal(), <details> and raw <select>", () => {
    const source = [
      "<dialog>",
      "  <details><summary>s</summary></details>",
      "</dialog>",
      "el.showModal();",
      "<select><option>a</option></select>",
    ].join("\n");
    const rules = scanSourceForNativeControls(source, "f.tsx").map((hit) => hit.rule);
    expect(rules).toEqual(
      expect.arrayContaining(["native-dialog-tag", "native-details", "native-dialog-call", "native-select"]),
    );
  });

  it("flags a popover attribute and a native number input", () => {
    const source = ['<div popover="auto">p</div>', '<input type="number" />'].join("\n");
    const rules = scanSourceForNativeControls(source, "f.tsx").map((hit) => hit.rule);
    expect(rules).toEqual(["native-popover", "native-number-input"]);
  });

  it("flags window.alert/confirm/prompt calls", () => {
    const source = ["window.alert('a');", "window.confirm('b');", "window.prompt('c');"].join("\n");
    expect(scanSourceForNativeControls(source, "f.tsx")).toHaveLength(3);
  });

  it("flags globalThis. and self. qualified alert/confirm/prompt calls", () => {
    const source = ["globalThis.confirm('a');", "self.alert('b');"].join("\n");
    const hits = scanSourceForNativeControls(source, "f.tsx");
    expect(hits.map((hit) => [hit.rule, hit.line])).toEqual([
      ["native-confirm", 1],
      ["native-confirm", 2],
    ]);
  });

  it("never flags a bare confirm call: Yappers's own confirmation service is reasonably named confirm", () => {
    const source = [
      "async function confirmLater() {}",
      "onClick={() => void confirm()}",
      "const result = await confirm({ title });",
    ].join("\n");
    expect(scanSourceForNativeControls(source, "f.tsx")).toEqual([]);
  });

  it("flags a bare alert or prompt call, which has no Yappers namesake", () => {
    const hits = scanSourceForNativeControls(['alert("x");', 'const v = prompt("x");'].join("\n"), "f.tsx");
    expect(hits.map((hit) => [hit.rule, hit.line])).toEqual([
      ["native-confirm", 1],
      ["native-confirm", 2],
    ]);
  });

  it("never flags a bare alert or prompt the file declares, imports or defines as a member", () => {
    const declared = ["function prompt(text: string) {}", "prompt('x');"].join("\n");
    const imported = ['import { prompt } from "./dialogs";', "prompt('x');"].join("\n");
    const member = ["interface Dialogs {", "  prompt(text: string): Promise<string>;", "}", "const d = { alert(x: string) {} };"].join(
      "\n",
    );
    expect(scanSourceForNativeControls(declared, "f.tsx")).toEqual([]);
    expect(scanSourceForNativeControls(imported, "f.tsx")).toEqual([]);
    expect(scanSourceForNativeControls(member, "f.tsx")).toEqual([]);
  });

  it("matches attribute names only at a name boundary, never inside data-* names or expressions", () => {
    const source = ['<div data-title="x" />', '<div data-popover-open="" />', "<div data-open={popover.open} />", "<div aria-label={title} />"].join(
      "\n",
    );
    expect(scanSourceForNativeControls(source, "f.tsx")).toEqual([]);
  });

  it('flags an expression-typed number input and an SVG <title> (a native tooltip)', () => {
    const source = ['<input type={"number"} />', "<svg><title>Tip</title></svg>"].join("\n");
    const rules = scanSourceForNativeControls(source, "f.tsx").map((hit) => hit.rule);
    expect(rules).toEqual(["native-number-input", "svg-title"]);
  });

  it("never flags identifiers that merely contain the banned words", () => {
    const source = [
      "const titleId = useId();",
      "function onConfirm() {}",
      "const confirmCancelled = true;",
      "titleId.length;",
    ].join("\n");
    expect(scanSourceForNativeControls(source, "f.tsx")).toEqual([]);
  });

  it("never flags a comment mentioning a banned construct as documentation, only real code", () => {
    const source = [
      "// Replaces every <select>. See also confirm() and window.showModal().",
      "/**",
      " * <dialog> and <details> are banned; this component replaces them.",
      " */",
      '<select><option>a</option></select>', // the real violation, after the comments
    ].join("\n");
    const hits = scanSourceForNativeControls(source, "f.tsx");
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({ rule: "native-select", line: 5 });
  });

  it("keeps line numbers accurate for code that follows a multi-line block comment", () => {
    const source = ["/*", "line 2", "line 3", "*/", '<div title="late">x</div>'].join("\n");
    const hits = scanSourceForNativeControls(source, "f.tsx");
    expect(hits).toEqual([{ file: "f.tsx", line: 5, rule: "title-attribute", text: expect.stringContaining("title=") }]);
  });

  it("a URL inside a string is never mistaken for the start of a comment", () => {
    const source = 'const href = "https://example.com"; <select />';
    const hits = scanSourceForNativeControls(source, "f.tsx");
    expect(hits.map((hit) => hit.rule)).toEqual(["native-select"]);
  });

  it("never flags the checkbox/radio/text/textarea inputs Yappers's own primitives render", () => {
    const source = [
      '<input type="checkbox" className="hub-visually-hidden" />',
      '<input type="radio" name="g" />',
      '<input type="text" />',
      '<input type="password" />',
      '<input type="search" />',
      "<textarea />",
    ].join("\n");
    expect(scanSourceForNativeControls(source, "f.tsx")).toEqual([]);
  });

  it("does not let an expression inside {...} or a quoted '>' close the tag early", () => {
    const source = '<div data-label={condition ? "a>b" : "c"} title="late">x</div>';
    const hits = scanSourceForNativeControls(source, "f.tsx");
    expect(hits.map((hit) => hit.rule)).toEqual(["title-attribute"]);
  });
});

describe("scanFilesForNativeControls / formatNativeControlHits", () => {
  it("scans several files in order and formats a readable one-line report", () => {
    const hits = scanDirectoryForNativeControls("/root", fakeReader());
    expect(formatNativeControlHits(hits)).toEqual([
      "/root/a.tsx:1 [title-attribute] <div title=\"x\" />",
    ]);
  });
});

function fakeReader(): DirectoryReader {
  const files = new Map<string, string>([
    ["/root/a.tsx", '<div title="x" />'],
    ["/root/b.tsx", '<button type="button">ok</button>'],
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
// definitions; the same dynamic-import pattern as tokenParity.test.ts and
// bootParity.test.ts, which read real files from disk the same way).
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

describe("scanDirectoryForNativeControls over the production src/ tree", () => {
  it("finds no native-control violations anywhere under src/ today", () => {
    // Test fixtures and scanner rule examples deliberately contain forbidden constructs;
    // all production features, mobile adapters, app code and shared primitives are scanned.
    const root = urlToPath(new URL("../../../", import.meta.url));
    const reader: DirectoryReader = {
      readDir: (dir) =>
        readdirSync(dir, { withFileTypes: true })
          .filter((entry) => !(entry.isDirectory() && ["guards", "test"].includes(entry.name)) && !entry.name.includes(".test."))
          .map((entry) => ({
            name: entry.name,
            isDirectory: () => entry.isDirectory(),
            isFile: () => entry.isFile(),
          })),
      readFile: (file) => readFileSync(file, "utf8"),
      join: (...parts) => parts.join("/"),
    };
    const hits = scanDirectoryForNativeControls(root, reader);
    // Every production owner must use house controls; there are no feature exemptions.
    expect(formatNativeControlHits(hits)).toEqual([]);
    // Reads the whole src/ tree from disk; a loaded machine needs more than the 5 s default.
  }, 60_000);
});
