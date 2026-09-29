import { describe, expect, it } from "vitest";

import { chunkRuns, highlightRuns, roleOfToken, runsFromTokens, type CodeRun } from "./codeHighlight";

function text(runs: readonly CodeRun[]): string {
  return runs.map((run) => run.text).join("");
}

/** The role each piece of `piece` carries in `runs` (runs are cut at role changes, not at words). */
function roleOf(runs: readonly CodeRun[], piece: string): string | null | undefined {
  return runs.find((run) => run.text.includes(piece))?.role;
}

describe("roleOfToken", () => {
  it("maps token types to roles and leaves identifiers and whitespace plain", () => {
    expect(roleOfToken("keyword")).toBe("keyword");
    expect(roleOfToken("string")).toBe("string");
    expect(roleOfToken("template")).toBe("string");
    expect(roleOfToken("comment")).toBe("comment");
    expect(roleOfToken("class_name")).toBe("type");
    expect(roleOfToken("deleted")).toBe("deleted");
    expect(roleOfToken("identifier")).toBeNull();
    expect(roleOfToken("variable")).toBeNull();
    expect(roleOfToken("space")).toBeNull();
    expect(roleOfToken("something_new")).toBeNull();
  });
});

describe("highlightRuns", () => {
  it("colours TypeScript by role and keeps every character", async () => {
    const source = '// note\nexport function plan(x: number): string { return `n${x}`; }\n';
    const runs = await highlightRuns(source, "typescript");
    expect(text(runs)).toBe(source);
    expect(roleOf(runs, "// note")).toBe("comment");
    expect(roleOf(runs, "export")).toBe("keyword");
    expect(roleOf(runs, "plan")).toBe("function");
    expect(runs.some((run) => run.role === "type" && run.text.includes("number"))).toBe(true);
    expect(runs.some((run) => run.role === "string")).toBe(true);
  });

  it("joins neighbours of one role into a single run", async () => {
    const runs = await highlightRuns("const a = 1;\n", "javascript");
    for (let index = 1; index < runs.length; index += 1) expect(runs[index]?.role).not.toBe(runs[index - 1]?.role);
  });

  it("loads every installed grammar and covers the whole text with it", async () => {
    const samples: Record<string, string> = {
      javascript: "let a = 1;\n",
      typescript: "let a: number = 1;\n",
      tsx: "const a = <div className=\"x\">{y}</div>;\n",
      json: '{"a": [1, true, null]}\n',
      html: '<a href="x">y</a>\n',
      css: "a { color: red; }\n",
      markdown: "# Title\n\n- item\n",
      bash: "echo \"hi\" | grep h\n",
      python: "def f(x):\n    return x\n",
      rust: "fn main() {}\n",
      go: "package main\n",
      sql: "SELECT a FROM t;\n",
      yaml: "a: 1\n",
      toml: "[a]\nb = 1\n",
      diff: "-old\n+new\n",
    };
    for (const [language, source] of Object.entries(samples)) {
      const runs = await highlightRuns(source, language as Parameters<typeof highlightRuns>[1]);
      expect(text(runs), language).toBe(source);
      expect(runs.some((run) => run.role !== null), language).toBe(true);
    }
  });

  it("colours a diff's added and removed lines", async () => {
    const runs = await highlightRuns("-old\n+new\n", "diff");
    expect(runs.some((run) => run.role === "deleted")).toBe(true);
    expect(runs.some((run) => run.role === "inserted")).toBe(true);
  });
});

describe("runsFromTokens", () => {
  it("clips a token that overlaps the one before it and keeps the gaps plain", () => {
    // Tokens are (type, start, end) triples: "ab " (keyword), "cd" overlapping it by one (keyword)
    // and "d" (string).
    const runs = runsFromTokens("ab cd", {
      tokens: Uint32Array.of(0, 0, 3, 0, 2, 4, 1, 4, 5),
      token_types: ["keyword", "string"],
    });
    expect(runs).toEqual([
      { role: "keyword", text: "ab c" },
      { role: "string", text: "d" },
    ]);
  });

  it("leaves text no token covers as plain runs, before, between and after", () => {
    const runs = runsFromTokens("  ab  ", {
      tokens: Uint32Array.of(0, 2, 4),
      token_types: ["keyword"],
    });
    expect(runs).toEqual([
      { role: null, text: "  " },
      { role: "keyword", text: "ab" },
      { role: null, text: "  " },
    ]);
  });
});

describe("chunkRuns", () => {
  it("gives one chunk for a short source, with every line ended by a newline", () => {
    const { chunks, lineCount, columns } = chunkRuns([{ role: null, text: "a\nbcd" }]);
    expect(lineCount).toBe(2);
    expect(columns).toBe(3);
    expect(chunks).toHaveLength(1);
    expect(chunks[0]).toMatchObject({ firstLine: 1, lineCount: 2 });
    expect(text(chunks[0]?.runs ?? [])).toBe("a\nbcd\n");
  });

  it("gives a source that ends in a newline no empty last line", () => {
    const { chunks, lineCount } = chunkRuns([{ role: null, text: "a\nb\n" }]);
    expect(lineCount).toBe(2);
    expect(text(chunks[0]?.runs ?? [])).toBe("a\nb\n");
  });

  it("keeps an empty line in the middle and at the end when the source has one", () => {
    expect(chunkRuns([{ role: null, text: "a\n\nb\n" }]).lineCount).toBe(3);
    expect(chunkRuns([{ role: null, text: "a\n\n" }]).lineCount).toBe(2);
  });

  it("shows an empty source as one empty line", () => {
    const { chunks, lineCount } = chunkRuns([]);
    expect(lineCount).toBe(1);
    expect(chunks).toEqual([{ firstLine: 1, lineCount: 1, runs: [{ role: null, text: "\n" }] }]);
  });

  it("cuts at whole lines and numbers each chunk from its first line", () => {
    const source = Array.from({ length: 7 }, (_, index) => `line ${index + 1}`).join("\n");
    const { chunks, lineCount } = chunkRuns([{ role: null, text: source }], 3);
    expect(lineCount).toBe(7);
    expect(chunks.map((chunk) => [chunk.firstLine, chunk.lineCount])).toEqual([
      [1, 3],
      [4, 3],
      [7, 1],
    ]);
    expect(chunks.map((chunk) => text(chunk.runs)).join("")).toBe(`${source}\n`);
    for (const chunk of chunks) expect(text(chunk.runs).split("\n").length - 1).toBe(chunk.lineCount);
  });

  it("splits a run that spans lines at the chunk boundary, keeping its role on both sides", () => {
    const runs: CodeRun[] = [
      { role: "comment", text: "/* one\ntwo\nthree */" },
      { role: null, text: "\nlast\n" },
    ];
    const { chunks } = chunkRuns(runs, 2);
    expect(chunks).toHaveLength(2);
    expect(chunks[0]?.runs).toEqual([{ role: "comment", text: "/* one\ntwo\n" }]);
    expect(chunks[1]?.runs).toEqual([
      { role: "comment", text: "three */" },
      { role: null, text: "\nlast\n" },
    ]);
  });

  it("counts a tab to the next multiple of four when it measures the widest line", () => {
    expect(chunkRuns([{ role: null, text: "\tab\nabcdefgh\n" }]).columns).toBe(8);
    expect(chunkRuns([{ role: null, text: "a\tb\n" }]).columns).toBe(5);
  });
});
