// A pure source scanner over production src/** (plan 7.3 step 5): flags the native
// constructs design-system 6.2 and D16 ban outright -- title attributes,
// SVG <title> elements (both show the native tooltip), native dialogs and
// popovers, alert/confirm/prompt, <details>, raw <select> and native
// type="number" inputs. It does not flag every native element:
// Hub's own primitives legitimately render a visually-hidden native
// <input type="checkbox|radio|text|password|search"> or <textarea> as the
// accessibility substrate (design-system 6.18, 6.19, 6.11-6.14), so those stay
// off this list.
//
// JSX-tag rules (title, svg title, select, details, dialog-as-tag, popover,
// number input) are tag-aware: they walk each JSX opening tag's own
// attribute span (respecting quotes and `{...}` expressions) and only fire on
// a *host* element -- a lowercase, unqualified tag name, exactly what React
// treats as a DOM element rather than a component -- so `<HubDialog
// title={title}>` or `<Section title="...">` (component props) never match,
// only a real `<div title="...">` would. Attribute names match only at a
// name boundary (after whitespace), with quoted values and `{...}`
// expression bodies blanked first, so `data-title="x"` or
// `data-open={popover.open}` never match. Call-expression rules (showModal,
// alert, confirm, prompt) scan whole lines instead, since they are not tied
// to a tag.
//
// "Pure" in the sense of plan 7.3: given source text in, the same violations
// out, no DOM or process access; scanning the filesystem is a thin,
// separately-testable wrapper below.

export type NativeControlRule =
  | "title-attribute"
  | "svg-title"
  | "native-dialog-tag"
  | "native-dialog-call"
  | "native-popover"
  | "native-confirm"
  | "native-details"
  | "native-select"
  | "native-number-input";

export interface NativeControlHit {
  readonly file: string;
  /** 1-based line number, of the JSX tag's `<` for tag rules, or of the call for call rules. */
  readonly line: number;
  readonly rule: NativeControlRule;
  /** The offending line, trimmed, for a readable report. */
  readonly text: string;
}

// ---------------------------------------------------------------------------
// JSX opening tags: a small hand-rolled walk, not a full parser. It tracks
// quote state and brace depth so a `>` or a quote inside a `{...}`
// expression or a string never ends the tag early.

interface JsxOpenTag {
  readonly tagName: string;
  readonly attrText: string;
  /** 1-based line of the tag's `<`. */
  readonly line: number;
}

function findJsxOpenTags(source: string): JsxOpenTag[] {
  const tags: JsxOpenTag[] = [];
  const len = source.length;
  let i = 0;
  let line = 1;
  while (i < len) {
    const ch = source[i];
    if (ch === "\n") {
      line++;
      i++;
      continue;
    }
    // A tag start: "<" followed by a letter (skips "</", "<>", "<=" and the like).
    if (ch === "<" && /[A-Za-z]/u.test(source[i + 1] ?? "")) {
      const tagLine = line;
      let j = i + 1;
      while (j < len && /[A-Za-z0-9.]/u.test(source[j])) j++;
      const tagName = source.slice(i + 1, j);
      let k = j;
      let braceDepth = 0;
      let quote: '"' | "'" | null = null;
      while (k < len) {
        const c = source[k];
        if (c === "\n") line++;
        if (quote !== null) {
          if (c === quote) quote = null;
        } else if (c === '"' || c === "'") {
          quote = c;
        } else if (c === "{") {
          braceDepth++;
        } else if (c === "}") {
          braceDepth = Math.max(0, braceDepth - 1);
        } else if (c === ">" && braceDepth === 0) {
          break;
        }
        k++;
      }
      tags.push({ tagName, attrText: source.slice(j, k), line: tagLine });
      i = k + 1;
      continue;
    }
    i++;
  }
  return tags;
}

/** React/JSX convention: an unqualified, lowercase-first tag name is a DOM host element. */
function isHostElement(tagName: string): boolean {
  return /^[a-z][a-zA-Z0-9]*$/u.test(tagName);
}

function lineTextAt(source: string, oneBasedLine: number): string {
  return (source.split(/\r?\n/u)[oneBasedLine - 1] ?? "").trim();
}

const TITLE_ATTR = /(?:^|\s)title\s*=/u;
const POPOVER_ATTR = /(?:^|\s)popover(?=[\s=/>]|$)/u;
const NUMBER_TYPE_ATTR = /(?:^|\s)type\s*=\s*(?:["']number["']|\{\s*["'`]number["'`]\s*\})/u;

/**
 * Blanks out the *interior* of every quoted attribute value, keeping the
 * quote characters themselves and the overall length, so the name-position
 * regexes below still see `name="` correctly but never match a word that
 * only happens to appear inside some other attribute's value --
 * `data-scope="popover"` is not a `popover` attribute.
 */
function withoutQuotedValues(attrText: string): string {
  return attrText.replace(/"([^"]*)"|'([^']*)'/gu, (match, doubleQuoted: string | undefined, singleQuoted: string | undefined) => {
    const inner = doubleQuoted ?? singleQuoted ?? "";
    const quote = match[0];
    return quote + " ".repeat(inner.length) + quote;
  });
}

/**
 * Blanks out the body of every `{...}` expression (nested braces included),
 * keeping the braces, newlines and overall length, so an identifier inside
 * an expression (`data-open={popover.open}`) is never read as an attribute
 * name.
 */
function withoutExpressions(attrText: string): string {
  let depth = 0;
  let out = "";
  for (const c of attrText) {
    if (c === "{") {
      depth++;
      out += depth === 1 ? c : " ";
    } else if (c === "}") {
      depth = Math.max(0, depth - 1);
      out += depth === 0 ? c : " ";
    } else {
      out += depth > 0 && c !== "\n" ? " " : c;
    }
  }
  return out;
}

function scanJsxTags(source: string, file: string): NativeControlHit[] {
  const hits: NativeControlHit[] = [];
  for (const tag of findJsxOpenTags(source)) {
    const text = lineTextAt(source, tag.line);
    if ((tag.tagName === "input" || tag.tagName === "Input" || tag.tagName.startsWith("Hub")) && NUMBER_TYPE_ATTR.test(tag.attrText)) {
      hits.push({ file, line: tag.line, rule: "native-number-input", text });
    }
    if (!isHostElement(tag.tagName)) continue;
    if (tag.tagName === "select") {
      hits.push({ file, line: tag.line, rule: "native-select", text });
    }
    if (tag.tagName === "details") {
      hits.push({ file, line: tag.line, rule: "native-details", text });
    }
    if (tag.tagName === "dialog") {
      hits.push({ file, line: tag.line, rule: "native-dialog-tag", text });
    }
    if (tag.tagName === "title") {
      hits.push({ file, line: tag.line, rule: "svg-title", text });
    }
    const attrNamesOnly = withoutExpressions(withoutQuotedValues(tag.attrText));
    // An iframe's title is its accessible name (WCAG 4.1.2), never a hover tooltip: allowed.
    if (TITLE_ATTR.test(attrNamesOnly) && tag.tagName !== "iframe") {
      hits.push({ file, line: tag.line, rule: "title-attribute", text });
    }
    if (POPOVER_ATTR.test(attrNamesOnly)) {
      hits.push({ file, line: tag.line, rule: "native-popover", text });
    }
  }
  return hits;
}

// showModal()/alert()/confirm()/prompt() are call expressions, not tags: a
// plain, whole-line scan is enough. A qualified call on a global object
// (`window.`, `globalThis.`, `self.`) is always the banned native. A bare
// `alert(` or `prompt(` is too, unless the file declares or imports a
// binding of that name or the line is a method signature or definition.
// A bare `confirm(` is never flagged: Hub's own confirmation service is
// reasonably named `confirm` (`shared/ui/overlay/{ConfirmHost,useConfirm}`,
// `HubFormDialog`'s submit), so it is Hub's own code far more often than the
// banned global.
const CALL_RULES: ReadonlyArray<{ id: NativeControlRule; pattern: RegExp }> = [
  { id: "native-dialog-call", pattern: /\.showModal\(/u },
  { id: "native-confirm", pattern: /(?<![.\w$])(?:window|globalThis|self)\.(?:alert|confirm|prompt)\(/u },
];

const BARE_NATIVE_CALLS = ["alert", "prompt"] as const;

/** Whether `source` declares or imports its own binding called `name`. */
function declaresBinding(source: string, name: string): boolean {
  const declaration = new RegExp(`\\b(?:function|const|let|var|class)\\s+${name}\\b`, "u");
  const namedImport = new RegExp(`\\bimport\\s*(?:type\\s+)?\\{[^}]*\\b${name}\\b[^}]*\\}`, "u");
  const defaultImport = new RegExp(`\\bimport\\s+${name}\\b`, "u");
  return declaration.test(source) || namedImport.test(source) || defaultImport.test(source);
}

function scanCalls(source: string, file: string): NativeControlHit[] {
  const hits: NativeControlHit[] = [];
  const lines = source.split(/\r?\n/u);
  const bareCalls = BARE_NATIVE_CALLS.filter((name) => !declaresBinding(source, name)).map((name) => ({
    call: new RegExp(`(?<![.\\w$])${name}\\(`, "u"),
    member: new RegExp(`(?<![.\\w$])${name}\\([^)]*\\)\\s*[:{]`, "u"),
  }));
  for (const [index, lineText] of lines.entries()) {
    const trimmed = lineText.trim();
    for (const rule of CALL_RULES) {
      if (rule.pattern.test(lineText)) {
        hits.push({ file, line: index + 1, rule: rule.id, text: trimmed });
      }
    }
    for (const bare of bareCalls) {
      if (bare.call.test(lineText) && !bare.member.test(lineText)) {
        hits.push({ file, line: index + 1, rule: "native-confirm", text: trimmed });
      }
    }
  }
  return hits;
}

/**
 * Blanks out `//` and `/* *\/` comments (keeping newlines, so line numbers
 * stay accurate), respecting string and template-literal boundaries so a
 * URL like `"https://x"` is never mistaken for the start of a comment. Not a
 * full tokenizer: a `/` that opens a regex literal is not specially
 * recognised, so a regex containing `//` could in principle be misread as a
 * comment start -- an accepted limitation for a source *scanner*, not a
 * parser.
 */
function stripComments(source: string): string {
  const len = source.length;
  let out = "";
  let i = 0;
  let stringChar: '"' | "'" | "`" | null = null;
  while (i < len) {
    const c = source[i];
    if (stringChar !== null) {
      if (c === "\\" && i + 1 < len) {
        out += c + source[i + 1];
        i += 2;
        continue;
      }
      out += c;
      if (c === stringChar) stringChar = null;
      i++;
      continue;
    }
    if (c === '"' || c === "'" || c === "`") {
      stringChar = c;
      out += c;
      i++;
      continue;
    }
    if (c === "/" && source[i + 1] === "/") {
      while (i < len && source[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && source[i + 1] === "*") {
      i += 2;
      while (i < len && !(source[i] === "*" && source[i + 1] === "/")) {
        out += source[i] === "\n" ? "\n" : " ";
        i++;
      }
      i = Math.min(len, i + 2);
      continue;
    }
    out += c;
    i++;
  }
  return out;
}

/** Scans one file's already-read source text. */
export function scanSourceForNativeControls(source: string, file: string): NativeControlHit[] {
  const code = stripComments(source);
  return [...scanJsxTags(code, file), ...scanCalls(code, file)].sort((a, b) => a.line - b.line);
}

/** Scans several already-read files (path -> source), in file order. */
export function scanFilesForNativeControls(
  files: ReadonlyMap<string, string> | ReadonlyArray<readonly [string, string]>,
): NativeControlHit[] {
  const entries = files instanceof Map ? files.entries() : files;
  const hits: NativeControlHit[] = [];
  for (const [file, source] of entries) {
    hits.push(...scanSourceForNativeControls(source, file));
  }
  return hits;
}

/** A one-line, human-readable report, stable for snapshotting. */
export function formatNativeControlHits(hits: readonly NativeControlHit[]): string[] {
  return hits.map((hit) => `${hit.file}:${hit.line} [${hit.rule}] ${hit.text}`);
}

// ---------------------------------------------------------------------------
// Filesystem walk (Node-only; used by the test. `reader` is injected so the
// scan itself stays dependency-free and testable without touching disk).

export interface DirectoryReader {
  readDir(dir: string): { name: string; isDirectory(): boolean; isFile(): boolean }[];
  readFile(path: string): string;
  join(...parts: string[]): string;
}

const SOURCE_EXTENSIONS = [".ts", ".tsx"];

/** Walks `root` for .ts/.tsx files and scans each one, in a stable (sorted) order. */
export function scanDirectoryForNativeControls(root: string, reader: DirectoryReader): NativeControlHit[] {
  const files: string[] = [];
  const walk = (dir: string) => {
    const entries = [...reader.readDir(dir)].sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      const full = reader.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile() && SOURCE_EXTENSIONS.some((ext) => entry.name.endsWith(ext))) {
        files.push(full);
      }
    }
  };
  walk(root);
  return scanFilesForNativeControls(files.map((file) => [file, reader.readFile(file)] as const));
}
