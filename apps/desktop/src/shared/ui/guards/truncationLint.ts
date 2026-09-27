// A pure CSS scanner over the theme packs' own skin stylesheets
// (styles/skins/shell-*.css), guarding the diacritic-clipping pattern MC2
// found twice in Relay and once in Night (multi-client-test-2026-09-27.md,
// "Second run", finding 2): a display or uppercase role set below about
// 1.15 line-height, combined with `overflow: hidden` (or `clip`) in the same
// rule, clips the dot off a Turkish capital I (İ) or the cedilla under a C
// or S (Ç, Ş) -- both sit outside a font's normal em-box at that height.
//
// The shared fix (styles/base/type.css's `[data-truncate][data-type="..."]`
// rule) widens the clip box with `padding-block` and a cancelling negative
// `margin-block` instead of loosening the line height, so a rule that already
// carries `padding-block` (that compensation, or a pack's own copy of it,
// scoped-spec/S46-style hand-rolled truncation) is never flagged: the point
// is the *combination* being unguarded, not the tight line-height alone
// (plenty of mono meta tags run line-height 1 on purpose and never clip,
// because they never set overflow).
//
// "Pure" in the sense of plan 7.3: given stylesheet text in, the same
// findings out, no filesystem access; scanning the pack directory is a thin,
// separately-testable wrapper below (mirrors guards/nativeControls.ts).

import type { DirectoryReader } from "./nativeControls";

export interface TruncationHit {
  readonly file: string;
  /** 1-based line of the rule's opening `{`. */
  readonly line: number;
  readonly selector: string;
  /** The offending line-height, as a multiple of the font size. */
  readonly ratio: number;
}

const TIGHT_LINE_HEIGHT_MAX = 1.15;

/** Blanks `/* ... *\/` comments, keeping newlines so line numbers stay accurate. */
function stripCssComments(css: string): string {
  let out = "";
  let i = 0;
  const len = css.length;
  while (i < len) {
    if (css[i] === "/" && css[i + 1] === "*") {
      i += 2;
      while (i < len && !(css[i] === "*" && css[i + 1] === "/")) {
        out += css[i] === "\n" ? "\n" : " ";
        i++;
      }
      i = Math.min(len, i + 2);
      continue;
    }
    out += css[i];
    i++;
  }
  return out;
}

interface RuleBlock {
  readonly selector: string;
  readonly body: string;
  /** 1-based line of the opening `{`. */
  readonly line: number;
}

/**
 * A small brace-depth walk (not a full parser): every `{...}` becomes one
 * block. A block's reported `body` is only its *own* declarations, never a
 * nested block's -- native CSS nesting wraps whole groups of rules in one
 * outer selector in this codebase (e.g. `.hub-exp-horizon { --var: ...;
 * [data-scope="x"] { ... } }`), and a naive full-span slice would smear an
 * unrelated `overflow: hidden` from one nested rule and a tight `font:` from
 * another together into a phantom match on the outer wrapper. Splitting the
 * text collected since the previous brace on its *last* top-of-stack
 * semicolon separates a parent's own trailing declarations (before the
 * semicolon) from a child selector that follows them (after it) -- CSS
 * selectors never contain a bare `;`. An at-rule wrapper (`@media (...) {
 * ... }`) is not itself reported as a rule -- its nested rule blocks are
 * still found individually, so a rule inside a reduced-motion or dark-mode
 * query is scanned like any other -- but text directly inside it (rare in
 * these files) is dropped rather than misattributed to the `@` selector.
 */
function extractRuleBlocks(css: string): RuleBlock[] {
  const blocks: RuleBlock[] = [];
  const stack: { ownParts: string[]; line: number; selector: string }[] = [];
  let segmentStart = 0;
  let line = 1;
  for (let i = 0; i < css.length; i++) {
    const c = css[i];
    if (c === "\n") line++;
    if (c === "{") {
      const since = css.slice(segmentStart, i);
      const splitAt = since.lastIndexOf(";");
      const parentDecl = since.slice(0, splitAt + 1);
      const selector = since.slice(splitAt + 1).trim();
      if (parentDecl !== "" && stack.length > 0) stack[stack.length - 1].ownParts.push(parentDecl);
      stack.push({ ownParts: [], line, selector });
      segmentStart = i + 1;
    } else if (c === "}") {
      const top = stack.pop();
      if (top !== undefined) {
        top.ownParts.push(css.slice(segmentStart, i));
        if (!top.selector.startsWith("@") && top.selector !== "") {
          blocks.push({ selector: top.selector, body: top.ownParts.join("\n"), line: top.line });
        }
        segmentStart = i + 1;
      }
    }
  }
  return blocks;
}

/** The `SIZEpx/LINEHEIGHT[px]` piece of a `font:` shorthand, as a ratio to the size. */
function tightestLineHeightRatio(body: string): number | null {
  let tightest: number | null = null;
  for (const match of body.matchAll(/font\s*:\s*[^;]*?([\d.]+)px\/([\d.]+)(px)?/gu)) {
    const size = Number(match[1]);
    const lineHeight = Number(match[2]);
    if (size <= 0 || Number.isNaN(lineHeight)) continue;
    const ratio = match[3] === "px" ? lineHeight / size : lineHeight;
    if (tightest === null || ratio < tightest) tightest = ratio;
  }
  return tightest;
}

const CLIPS = /overflow(?:-y)?\s*:\s*(?:hidden|clip)\b/u;
const COMPENSATED = /padding-block/u;

/** Scans one already-read stylesheet's source text. */
export function scanCssForClippedDisplayType(source: string, file: string): TruncationHit[] {
  const hits: TruncationHit[] = [];
  for (const block of extractRuleBlocks(stripCssComments(source))) {
    const ratio = tightestLineHeightRatio(block.body);
    if (ratio === null || ratio >= TIGHT_LINE_HEIGHT_MAX) continue;
    if (!CLIPS.test(block.body) || COMPENSATED.test(block.body)) continue;
    hits.push({ file, line: block.line, selector: block.selector, ratio });
  }
  return hits;
}

/** Scans several already-read files (path -> source), in file order. */
export function scanFilesForClippedDisplayType(
  files: ReadonlyMap<string, string> | ReadonlyArray<readonly [string, string]>,
): TruncationHit[] {
  const entries = files instanceof Map ? files.entries() : files;
  const hits: TruncationHit[] = [];
  for (const [file, source] of entries) {
    hits.push(...scanCssForClippedDisplayType(source, file));
  }
  return hits;
}

/** A one-line, human-readable report, stable for snapshotting. */
export function formatTruncationHits(hits: readonly TruncationHit[]): string[] {
  return hits.map((hit) => `${hit.file}:${hit.line} [line-height ${hit.ratio}] ${hit.selector}`);
}

// ---------------------------------------------------------------------------
// Filesystem walk (Node-only; used by the test). Reuses guards/nativeControls's
// DirectoryReader so both scanners take the same real-fs adapter.

/**
 * Walks `dir` (non-recursive: the pack skins all live flat in styles/skins)
 * for `.css` files, in a stable order.
 */
export function scanDirectoryForClippedDisplayType(dir: string, reader: DirectoryReader): TruncationHit[] {
  const files = [...reader.readDir(dir)]
    .filter((entry) => entry.isFile() && entry.name.endsWith(".css"))
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((entry) => reader.join(dir, entry.name));
  return scanFilesForClippedDisplayType(files.map((file) => [file, reader.readFile(file)] as const));
}
