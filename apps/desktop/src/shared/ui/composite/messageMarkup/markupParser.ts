// The parser of a message's text (test round 1, T21): Discord's small markup, read into a tree
// (`markupTypes.ts`) and never into HTML. It reads
//   **bold**  *italic*  _italic_  __underline__  ~~strike~~  ||spoiler||  `code`
//   ```lang fenced code```  > quotes and >>> quotes  and web addresses,
// and a backslash before a mark keeps it as it is. Rules that keep it safe and predictable:
//  - Code wins over markup: nothing inside a code span or block is read, and a mark inside one
//    never closes a mark outside it.
//  - A mark with no partner, or with nothing between the two, stays as the text it was.
//  - "_" and "__" open and close only at the edge of a word ("snake_case" stays as written).
//  - The work is linear in the text: a search that failed once is not repeated for a later
//    mark of the same kind, marks are matched from a stack, and nesting is bounded. A text over
//    `MAX_PARSED_CHARS` is shown as it is.
// A parser instance caches its trees by message text, so a long list of rows reads each text once.

import { matchLinkAt } from "./linkSyntax";
import type { BlockNode, InlineNode, InlineStyle, MarkupDocument, TextAtom } from "./markupTypes";

/** Texts longer than this are not read for markup at all. */
export const MAX_PARSED_CHARS = 65_536;
/** How many trees an instance keeps, least recently used out first. */
const CACHE_ENTRIES = 512;
/** Longer texts are parsed each time rather than kept. */
const CACHED_CHARS_MAX = 8_192;
/** A quote inside a quote inside a quote is text. */
const MAX_QUOTE_DEPTH = 2;
/** Styles nested deeper than this are text: the renderer recurses. */
const MAX_INLINE_DEPTH = 8;
/** What can follow a backslash to be kept as itself. */
const ESCAPABLE = new Set(["\\", "`", "*", "_", "~", "|", ">", "<", "@"]);
/** The word after an opening fence names a language when it looks like one. */
const LANGUAGE_WORD = /^[A-Za-z0-9_+#.-]{1,20}$/u;

export interface MarkupParserOptions {
  /**
   * Finds the stretches of a paragraph's text that stay whole (see `TextAtom`), in order and not
   * overlapping. Called once for each paragraph, with that paragraph's text.
   */
  findAtoms?(text: string): readonly TextAtom[];
}

export interface MarkupParser {
  /** The tree of `text`; the same tree for the same text. */
  parse(text: string): MarkupDocument;
}

// ---------------------------------------------------------------------------
// Blocks

/** Lines without their blank ends. */
function trimBlankLines(lines: readonly string[]): string[] {
  let start = 0;
  let end = lines.length;
  while (start < end && lines[start]!.trim() === "") start += 1;
  while (end > start && lines[end - 1]!.trim() === "") end -= 1;
  return lines.slice(start, end);
}

interface Fence {
  block: BlockNode;
  /** Text that followed the closing fence on its line. */
  tail: string;
  /** The line to go on from. */
  next: number;
}

/** The fenced block that opens on `lines[index]`, or null when it never closes or holds nothing. */
function readFence(lines: readonly string[], index: number): Fence | null {
  const opening = lines[index]!.slice(3);
  const sameLine = opening.indexOf("```");
  if (sameLine >= 0) {
    const inner = opening.slice(0, sameLine);
    if (inner.trim() === "") return null;
    const tail = opening.slice(sameLine + 3);
    return {
      block: { kind: "code", language: null, text: inner },
      tail: tail.trim() === "" ? "" : tail,
      next: index + 1,
    };
  }
  for (let line = index + 1; line < lines.length; line += 1) {
    const at = lines[line]!.indexOf("```");
    if (at < 0) continue;
    const body = lines.slice(index + 1, line);
    if (at > 0) body.push(lines[line]!.slice(0, at));
    const head = opening.trim();
    const language = LANGUAGE_WORD.test(head) ? head : null;
    // Text on the opening line that is not one word is the code's first line.
    const codeLines = language === null && head !== "" ? [opening, ...body] : body;
    const code = trimBlankLines(codeLines).join("\n");
    if (code.trim() === "") return null;
    const tail = lines[line]!.slice(at + 3);
    return {
      block: { kind: "code", language, text: code },
      tail: tail.trim() === "" ? "" : tail,
      next: line + 1,
    };
  }
  return null;
}

function parseBlocks(
  text: string,
  depth: number,
  findAtoms: MarkupParserOptions["findAtoms"],
): BlockNode[] {
  const lines = text.split("\n");
  const blocks: BlockNode[] = [];
  let flow: string[] = [];

  function flush(): void {
    const kept = trimBlankLines(flow);
    flow = [];
    if (kept.length > 0) {
      blocks.push({ kind: "paragraph", children: parseInline(kept.join("\n"), findAtoms) });
    }
  }

  let index = 0;
  while (index < lines.length) {
    const line = lines[index]!;
    if (line.startsWith("```")) {
      const fence = readFence(lines, index);
      if (fence !== null) {
        flush();
        blocks.push(fence.block);
        if (fence.tail !== "") flow.push(fence.tail);
        index = fence.next;
        continue;
      }
    }
    if (depth < MAX_QUOTE_DEPTH && line.startsWith(">>> ")) {
      const content = [line.slice(4), ...lines.slice(index + 1)].join("\n");
      if (content.trim() !== "") {
        flush();
        blocks.push({ kind: "quote", children: parseBlocks(content, depth + 1, findAtoms) });
        break;
      }
    } else if (depth < MAX_QUOTE_DEPTH && (line.startsWith("> ") || line === ">")) {
      let end = index;
      while (end < lines.length && (lines[end]!.startsWith("> ") || lines[end] === ">")) end += 1;
      const content = lines.slice(index, end).map((quoted) => quoted.slice(2)).join("\n");
      if (content.trim() !== "") {
        flush();
        blocks.push({ kind: "quote", children: parseBlocks(content, depth + 1, findAtoms) });
        index = end;
        continue;
      }
    }
    flow.push(line);
    index += 1;
  }
  flush();
  return blocks;
}

// ---------------------------------------------------------------------------
// Inline

/** An opened mark waiting for its partner: the nodes read since it are its children. */
interface Frame {
  char: string;
  /** How many of the mark's characters are still open. */
  open: number;
  children: InlineNode[];
}

function appendText(children: InlineNode[], text: string): void {
  const last = children[children.length - 1];
  if (last !== undefined && last.kind === "text") {
    children[children.length - 1] = { kind: "text", text: last.text + text };
  } else {
    children.push({ kind: "text", text });
  }
}

function appendAll(target: InlineNode[], nodes: readonly InlineNode[]): void {
  for (const node of nodes) {
    if (node.kind === "text") appendText(target, node.text);
    else target.push(node);
  }
}

function styleOf(char: string, used: number): InlineStyle {
  if (char === "~") return "strike";
  if (char === "|") return "spoiler";
  if (used === 2) return char === "*" ? "bold" : "underline";
  return "italic";
}

/** The character that ends at `index`, or "" at the start. */
function characterBefore(text: string, index: number): string {
  if (index <= 0) return "";
  const low = text.charCodeAt(index - 1);
  if (low >= 0xdc00 && low <= 0xdfff && index > 1) {
    const high = text.charCodeAt(index - 2);
    if (high >= 0xd800 && high <= 0xdbff) return text.slice(index - 2, index);
  }
  return text[index - 1]!;
}

/** The character that begins at `index`, or "" at the end. */
function characterAt(text: string, index: number): string {
  if (index >= text.length) return "";
  const point = text.codePointAt(index)!;
  return String.fromCodePoint(point);
}

const WHITESPACE = /^\s$/u;
const PUNCTUATION = /^[\p{P}\p{S}]$/u;

/**
 * Whether a run of `char` before `after` and after `before` may open a mark, and may close one.
 * A mark opens before a character that is not white space and closes after one; "_" also needs
 * the edge of a word on the outer side, so the marks inside "snake_case_name" stay text.
 */
function flanking(
  char: string,
  before: string,
  after: string,
): { canOpen: boolean; canClose: boolean } {
  const spaceBefore = before === "" || WHITESPACE.test(before);
  const spaceAfter = after === "" || WHITESPACE.test(after);
  let canOpen = !spaceAfter;
  let canClose = !spaceBefore;
  if (char === "_") {
    canOpen &&= before === "" || spaceBefore || PUNCTUATION.test(before);
    canClose &&= after === "" || spaceAfter || PUNCTUATION.test(after);
  }
  return { canOpen, canClose };
}

/** The styled runs, code, links and atoms of one stretch of text, without blocks. */
export function parseInline(text: string, findAtoms: MarkupParserOptions["findAtoms"]): InlineNode[] {
  const atoms = findAtoms?.(text) ?? [];
  const frames: Frame[] = [{ char: "", open: 0, children: [] }];
  const top = () => frames[frames.length - 1]!;
  // A search for a code span's closing run that failed from here on fails for a later one too.
  const noCloserFrom = new Map<number, number>();
  let atomIndex = 0;
  let plainStart = 0;

  function flushPlain(end: number): void {
    if (end > plainStart) appendText(top().children, text.slice(plainStart, end));
  }

  /** Gives up the top mark: its characters come back as text, before what it held. */
  function flattenTop(): void {
    const frame = frames.pop()!;
    const parent = top().children;
    if (frame.open > 0) appendText(parent, frame.char.repeat(frame.open));
    appendAll(parent, frame.children);
  }

  function processMarks(char: string, count: number, canOpen: boolean, canClose: boolean): void {
    const paired = char === "~" || char === "|";
    let remaining = count;
    while (remaining > 0 && canClose) {
      let index = frames.length - 1;
      while (
        index > 0 &&
        !(frames[index]!.char === char && frames[index]!.open >= (paired ? 2 : 1))
      ) {
        index -= 1;
      }
      const frame = frames[index]!;
      if (index === 0 || frame.children.length === 0) break;
      const used = paired ? (remaining >= 2 ? 2 : 0) : remaining >= 2 && frame.open >= 2 ? 2 : 1;
      if (used === 0) break;
      while (frames.length - 1 > index) flattenTop();
      const styled: InlineNode = {
        kind: "styled",
        style: styleOf(char, used),
        children: frame.children,
      };
      frame.open -= used;
      remaining -= used;
      if (frame.open > 0) {
        frame.children = [styled];
      } else {
        frames.pop();
        top().children.push(styled);
      }
    }
    if (remaining === 0) return;
    // A paired mark opens with both of its characters, or it is text.
    if (canOpen && frames.length <= MAX_INLINE_DEPTH && (!paired || remaining >= 2)) {
      frames.push({ char, open: remaining, children: [] });
    } else {
      appendText(top().children, char.repeat(remaining));
    }
  }

  /** The end of the code span that opens with the run ending at `runEnd`, or -1. */
  function codeSpanEnd(runEnd: number, run: number): number {
    const failed = noCloserFrom.get(run);
    if (failed !== undefined && runEnd >= failed) return -1;
    let from = runEnd;
    while (from < text.length) {
      const tick = text.indexOf("`", from);
      if (tick < 0) break;
      let end = tick;
      while (text[end] === "`") end += 1;
      if (end - tick === run) return tick;
      from = end;
    }
    noCloserFrom.set(run, runEnd);
    return -1;
  }

  let index = 0;
  while (index < text.length) {
    const atom = atoms[atomIndex];
    if (atom !== undefined) {
      if (atom.start < index) {
        atomIndex += 1;
        continue;
      }
      if (atom.start === index) {
        flushPlain(index);
        const atomText = text.slice(atom.start, atom.end);
        top().children.push({ kind: "atom", tag: atom.tag, text: atomText });
        index = atom.end;
        plainStart = index;
        atomIndex += 1;
        continue;
      }
    }
    const char = text[index]!;
    if (char === "\\") {
      const next = text[index + 1];
      if (next !== undefined && ESCAPABLE.has(next)) {
        flushPlain(index);
        appendText(top().children, next);
        index += 2;
        plainStart = index;
        continue;
      }
    } else if (char === "`") {
      let runEnd = index;
      while (text[runEnd] === "`") runEnd += 1;
      const close = codeSpanEnd(runEnd, runEnd - index);
      const inner = close < 0 ? "" : text.slice(runEnd, close);
      if (close >= 0 && inner.trim() !== "") {
        flushPlain(index);
        const padded = inner.length > 2 && inner.startsWith(" ") && inner.endsWith(" ");
        top().children.push({ kind: "code", text: padded ? inner.slice(1, -1) : inner });
        index = close + (runEnd - index);
        plainStart = index;
      } else {
        // No partner: the run is text, all of it at once.
        index = runEnd;
      }
      continue;
    } else if (char === "<" || char === "h" || char === "H" || char === "w" || char === "W") {
      const link = matchLinkAt(text, index);
      if (link !== null) {
        flushPlain(index);
        top().children.push({
          kind: "link",
          text: text.slice(link.start, link.end),
          href: link.href,
          embeddable: link.embeddable,
        });
        index = link.next;
        plainStart = index;
        continue;
      }
    } else if (char === "*" || char === "_" || char === "~" || char === "|") {
      let runEnd = index;
      while (text[runEnd] === char) runEnd += 1;
      const count = runEnd - index;
      if (count >= ((char === "~" || char === "|") ? 2 : 1)) {
        flushPlain(index);
        const { canOpen, canClose } = flanking(
          char,
          characterBefore(text, index),
          characterAt(text, runEnd),
        );
        processMarks(char, count, canOpen, canClose);
        plainStart = runEnd;
      }
      index = runEnd;
      continue;
    }
    index += 1;
  }
  flushPlain(text.length);
  while (frames.length > 1) flattenTop();
  return frames[0]!.children;
}

// ---------------------------------------------------------------------------
// The parser with its cache

/** A parser that keeps the trees of the texts it read (see the top of this file). */
export function createMarkupParser(options: MarkupParserOptions = {}): MarkupParser {
  const cache = new Map<string, MarkupDocument>();

  function read(text: string): MarkupDocument {
    if (text.length > MAX_PARSED_CHARS) {
      return [{ kind: "paragraph", children: [{ kind: "text", text }] }];
    }
    const normal = text.includes("\r") ? text.replace(/\r\n?/gu, "\n") : text;
    return parseBlocks(normal, 0, options.findAtoms);
  }

  return {
    parse(text) {
      const held = cache.get(text);
      if (held !== undefined) {
        // Least recently used goes first: a hit moves to the back.
        cache.delete(text);
        cache.set(text, held);
        return held;
      }
      const document = read(text);
      if (text.length <= CACHED_CHARS_MAX) {
        cache.set(text, document);
        if (cache.size > CACHE_ENTRIES) cache.delete(cache.keys().next().value!);
      }
      return document;
    },
  };
}
