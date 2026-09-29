// Syntax colouring for the code view, over twinkleplop's `tokenize()`. A
// language package loads on first use (each is its own chunk); its tokens
// become runs of text with a role, and the roles take their colours from the
// active look's palette tokens in `styles/features/attachment-viewer.css`, so
// no twinkleplop theme is involved. Runs are cut into chunks of whole lines
// so the view can skip the layout of the chunks that are off screen.

import type { LanguageFactory, TokenizeResult } from "@twinkleplop/core";

import type { CodeLanguage } from "../../files/fileKind";

/** What a run of code is, for colouring; a run with no role is plain text. */
export type TokenRole =
  | "keyword"
  | "string"
  | "number"
  | "comment"
  | "function"
  | "type"
  | "property"
  | "punctuation"
  | "tag"
  | "attribute"
  | "escape"
  | "meta"
  | "heading"
  | "strong"
  | "emphasis"
  | "link"
  | "deleted"
  | "inserted"
  | "changed";

export interface CodeRun {
  role: TokenRole | null;
  text: string;
}

/** Token type names (`@twinkleplop/core/tokens`) to roles; a type not listed is plain. */
const ROLE_OF_TOKEN: Readonly<Partial<Record<string, TokenRole>>> = {
  keyword: "keyword",
  selector: "tag",
  tag_name: "tag",
  array_table_header: "keyword",
  list_marker: "keyword",
  task_marker: "keyword",
  blockquote_marker: "keyword",
  directive: "keyword",
  doc_marker: "keyword",
  string: "string",
  template: "string",
  code: "string",
  code_open: "string",
  code_close: "string",
  code_block: "string",
  raw_code_block: "string",
  number: "number",
  boolean: "number",
  constant: "number",
  datetime: "number",
  unit: "number",
  bit: "number",
  null: "number",
  comment: "comment",
  doctype: "comment",
  function: "function",
  builtin: "function",
  type: "type",
  class_name: "type",
  namespace: "type",
  lifetime: "type",
  variant: "type",
  selector_class: "type",
  selector_id: "type",
  selector_pseudo: "type",
  property: "property",
  operator: "punctuation",
  punctuation: "punctuation",
  attr_name: "attribute",
  attribute: "attribute",
  attr_sigil: "attribute",
  decorator: "attribute",
  css_variable: "attribute",
  escape: "escape",
  string_escape: "escape",
  entity: "escape",
  regex: "escape",
  label: "meta",
  heading_marker: "meta",
  hr: "meta",
  code_fence: "meta",
  code_language: "meta",
  front_matter_marker: "meta",
  hash: "meta",
  format: "meta",
  heading: "heading",
  bold: "strong",
  italic: "emphasis",
  link_text: "link",
  url: "link",
  url_link: "link",
  url_title: "link",
  autolink: "link",
  deleted: "deleted",
  deleted_marker: "deleted",
  inserted: "inserted",
  inserted_marker: "inserted",
  changed: "changed",
  changed_marker: "changed",
};

/** The role of one token type, or null for plain text. */
export function roleOfToken(type: string): TokenRole | null {
  return ROLE_OF_TOKEN[type] ?? null;
}

type LanguageModule = { tokenize: LanguageFactory };

const LANGUAGE_MODULES: Readonly<Record<CodeLanguage, () => Promise<LanguageModule>>> = {
  javascript: () => import("@twinkleplop/javascript"),
  typescript: () => import("@twinkleplop/typescript"),
  tsx: () => import("@twinkleplop/tsx"),
  json: () => import("@twinkleplop/json"),
  html: () => import("@twinkleplop/html"),
  css: () => import("@twinkleplop/css"),
  markdown: () => import("@twinkleplop/markdown"),
  bash: () => import("@twinkleplop/bash"),
  python: () => import("@twinkleplop/python"),
  rust: () => import("@twinkleplop/rust"),
  go: () => import("@twinkleplop/go"),
  sql: () => import("@twinkleplop/sql"),
  yaml: () => import("@twinkleplop/yaml"),
  toml: () => import("@twinkleplop/toml"),
  diff: () => import("@twinkleplop/diff"),
};

/** Appends text to the runs, joining it to the last run when the role is the same. */
function push(runs: CodeRun[], role: TokenRole | null, text: string): void {
  if (text.length === 0) return;
  const last = runs.at(-1);
  if (last !== undefined && last.role === role) last.text += text;
  else runs.push({ role, text });
}

/**
 * The tokens of one tokenizer pass as runs covering all of `source`: text
 * between tokens (spaces, anything the grammar left out) is plain, and
 * neighbours with the same role are one run. Tokens arrive in order; one that
 * overlaps its predecessor is clipped.
 */
export function runsFromTokens(source: string, result: TokenizeResult): CodeRun[] {
  const { tokens, token_types: types } = result;
  const roles = types.map(roleOfToken);
  const runs: CodeRun[] = [];
  let cursor = 0;
  for (let index = 0; index + 2 < tokens.length; index += 3) {
    const start = Math.max(tokens[index + 1]!, cursor);
    const end = Math.min(tokens[index + 2]!, source.length);
    if (end <= start) continue;
    push(runs, null, source.slice(cursor, start));
    push(runs, roles[tokens[index]!]!, source.slice(start, end));
    cursor = end;
  }
  push(runs, null, source.slice(cursor));
  return runs;
}

/** `source` coloured by `language`'s grammar, as runs covering all of it. */
export async function highlightRuns(source: string, language: CodeLanguage): Promise<CodeRun[]> {
  const { tokenize } = await LANGUAGE_MODULES[language]();
  return runsFromTokens(source, tokenize()(source));
}

/** Lines per chunk: the unit the view lays out (or skips) at a time. */
export const LINES_PER_CHUNK = 200;

export interface CodeChunk {
  /** The 1-based number of the chunk's first line. */
  firstLine: number;
  lineCount: number;
  /** Runs holding exactly `lineCount` lines, each ending in a newline. */
  runs: CodeRun[];
}

export interface ChunkedCode {
  chunks: CodeChunk[];
  lineCount: number;
  /** The widest line in columns, tabs counting to the next multiple of `TAB_SIZE`. */
  columns: number;
}

export const TAB_SIZE = 4;

/**
 * Cuts runs into chunks of `linesPerChunk` lines. Every line ends in a
 * newline (one is added at the end of a source that lacks it, and a source
 * that ends in a newline gets no empty last line), so a chunk of N lines is
 * N line boxes in a `pre` and lines up with its line numbers.
 */
export function chunkRuns(runs: readonly CodeRun[], linesPerChunk = LINES_PER_CHUNK): ChunkedCode {
  const chunks: CodeChunk[] = [];
  let current: CodeRun[] = [];
  let inChunk = 0;
  let total = 0;
  let column = 0;
  let columns = 0;
  let open = false;

  function closeChunk() {
    chunks.push({ firstLine: total - inChunk + 1, lineCount: inChunk, runs: current });
    current = [];
    inChunk = 0;
  }

  function endLine() {
    total += 1;
    inChunk += 1;
    columns = Math.max(columns, column);
    column = 0;
    open = false;
    if (inChunk === linesPerChunk) closeChunk();
  }

  for (const run of runs) {
    let from = 0;
    while (from < run.text.length) {
      const newline = run.text.indexOf("\n", from);
      const to = newline === -1 ? run.text.length : newline + 1;
      const part = run.text.slice(from, to);
      push(current, run.role, part);
      open = true;
      for (const character of newline === -1 ? part : part.slice(0, -1)) {
        column += character === "\t" ? TAB_SIZE - (column % TAB_SIZE) : 1;
      }
      if (newline !== -1) endLine();
      from = to;
    }
  }
  if (open) {
    push(current, null, "\n");
    endLine();
  }
  if (inChunk > 0) closeChunk();
  if (chunks.length === 0) {
    chunks.push({ firstLine: 1, lineCount: 1, runs: [{ role: null, text: "\n" }] });
  }
  return { chunks, lineCount: Math.max(1, total), columns };
}
