const fsModule: string = "node:fs";
const pathModule: string = "node:path";
const urlModule: string = "node:url";
const { readdirSync, readFileSync } = (await import(/* @vite-ignore */ fsModule)) as {
  readdirSync(path: string, options: { withFileTypes: true }): Array<{ name: string; isDirectory(): boolean }>;
  readFileSync(path: string, encoding: "utf8"): string;
};
const { join } = (await import(/* @vite-ignore */ pathModule)) as {
  join(...parts: string[]): string;
};
const { fileURLToPath } = (await import(/* @vite-ignore */ urlModule)) as {
  fileURLToPath(url: URL): string;
};
import { parseAst } from "rolldown/parseAst";
import { describe, expect, it } from "vitest";

const SOURCE_ROOT = fileURLToPath(new URL("../..", import.meta.url));

/** Files that are an internal design gallery, not product copy. */
const ALLOWED_FILES = new Set(["shared/theme/TokenGallery.tsx"]);

/** Brand, font and protocol-example strings that are not translated. */
const ALLOWED_TEXT = new Set(["Monda", "Fira Code", "https://relay.example.org", "developers.giphy.com"]);

const COPY_ATTRIBUTES = new Set(["aria-label", "aria-description", "title", "placeholder", "alt"]);

interface AstNode {
  type: string;
  start?: number;
  value?: unknown;
  name?: { type: string; name?: string };
  attributes?: AstNode[];
  [key: string]: unknown;
}

function sourceFiles(directory = ""): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(join(SOURCE_ROOT, directory), { withFileTypes: true })) {
    const path = directory === "" ? entry.name : `${directory}/${entry.name}`;
    if (entry.isDirectory()) {
      if (["dev", "test", "node_modules"].includes(entry.name)) continue;
      files.push(...sourceFiles(path));
    } else if (entry.name.endsWith(".tsx") && !/\.(test|spec)\.tsx$/.test(entry.name)) {
      files.push(path);
    }
  }
  return files;
}

function lineAt(source: string, index: number): number {
  return source.slice(0, index).split("\n").length;
}

/** JSX text that reads as prose, not a stray symbol or whitespace. */
function isProse(text: string): boolean {
  return /[A-Za-z]{2}/.test(text) && /[A-Za-z]/.test(text[0] ?? "");
}

function visit(node: unknown, onNode: (node: AstNode) => void): void {
  if (Array.isArray(node)) {
    for (const item of node) visit(item, onNode);
    return;
  }
  if (typeof node !== "object" || node === null) return;
  const typed = node as AstNode;
  if (typeof typed.type === "string") onNode(typed);
  for (const [key, value] of Object.entries(typed)) {
    if (key === "start" || key === "end" || key === "type") continue;
    if (typeof value === "object" && value !== null) visit(value, onNode);
  }
}

function jsxViolations(file: string, source: string, ast: AstNode): string[] {
  const violations: string[] = [];
  visit(ast, (node) => {
    if (node.type === "JSXText" && typeof node.value === "string") {
      const text = node.value.replace(/\s+/g, " ").trim();
      if (!text || ALLOWED_TEXT.has(text) || !isProse(text)) return;
      violations.push(`${file}:${lineAt(source, node.start ?? 0)}: ${text}`);
    }
    if (node.type === "JSXAttribute" && node.name?.name !== undefined) {
      const name = node.name.name;
      if (!COPY_ATTRIBUTES.has(name)) return;
      const value = node.value as AstNode | string | null | undefined;
      const literal = typeof value === "string"
        ? value
        : value !== null && typeof value === "object" && value.type === "Literal" && typeof value.value === "string"
          ? value.value
          : null;
      if (literal === null) return;
      const text = literal.trim();
      if (!text || ALLOWED_TEXT.has(text) || !/[A-Za-z]/.test(text)) return;
      violations.push(`${file}:${lineAt(source, node.start ?? 0)}: ${name}="${text}"`);
    }
  });
  return violations;
}

describe("user-visible copy comes from a catalog", () => {
  it("would reject a newly hard-coded sentence and label", () => {
    const source = 'export const X = () => <div aria-label="Hard coded">Hello there</div>;';
    const ast = parseAst(source, { lang: "tsx", sourceType: "module" }, "sample.tsx") as unknown as AstNode;
    expect(jsxViolations("sample.tsx", source, ast)).toEqual([
      'sample.tsx:1: aria-label="Hard coded"',
      "sample.tsx:1: Hello there",
    ]);
  });

  it("has no hard-coded JSX text or copy-bearing attribute outside the allowlist", () => {
    const violations: string[] = [];
    for (const file of sourceFiles()) {
      if (ALLOWED_FILES.has(file)) continue;
      const source = readFileSync(join(SOURCE_ROOT, file), "utf8");
      const ast = parseAst(source, { lang: "tsx", sourceType: "module" }, file) as unknown as AstNode;
      violations.push(...jsxViolations(file, source, ast));
    }
    expect(violations).toEqual([]);
    // Parses every source file: seconds of work that a loaded machine stretches past the default.
  }, 60_000);
});
