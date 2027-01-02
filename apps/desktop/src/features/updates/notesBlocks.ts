// Reads release notes (Markdown written outside the app) into blocks the app draws itself. Text,
// quotes and fenced code go through the message parser (`messageMarkup/markupParser.ts`); this
// adds the blocks a message does not have: headings, a line that is only bold (a heading too),
// bullet and numbered lists with one nested level, and labelled links. Tables are left out.
// Nothing here makes HTML, and a mark it does not know stays as the text it was.

import { createMarkupParser, parseInline } from "../../shared/ui/composite/messageMarkup/markupParser";
import { plainText } from "../../shared/ui/composite/messageMarkup/markupText";
import type { BlockNode, InlineNode, MarkupDocument, TextAtom } from "../../shared/ui/composite/messageMarkup/markupTypes";
import { MAX_NOTES_CHARS } from "./updateModel";

export interface NotesList {
  kind: "list";
  ordered: boolean;
  /** The number an ordered list begins with. */
  start: number;
  items: NotesItem[];
}
export interface NotesItem { children: readonly InlineNode[]; lists: NotesList[] }
export type NotesBlock =
  | { kind: "heading"; children: readonly InlineNode[] }
  | { kind: "text"; document: MarkupDocument }
  | NotesList;

/** `[label](address)`, or `![label](address)` for a picture, which shows as its label. */
const LABELLED = /(!?)\[([^[\]\n]{1,300})\]\(([^\s()]*(?:\([^\s()]*\)[^\s()]*)*)\)/gu;
const HEADING = /^ {0,3}#{1,6}[ \t]+(.*)$/u;
const MARKER = /^([ \t]*)(?:([-*+])|(\d{1,9})[.)])[ \t]+(.*)$/u;
const FENCE = "```";
/** An item indented at least this far belongs to the item above it. */
const NESTED_INDENT = 2;

/** The tag of a labelled link's atom (`TextAtom`). */
const LABELLED_LINK = "labelled-link";

function findLabelledLinks(text: string): TextAtom[] {
  return [...text.matchAll(LABELLED)].map((match) => (
    { start: match.index, end: match.index + match[0].length, tag: LABELLED_LINK }
  ));
}

const parser = createMarkupParser({ findAtoms: findLabelledLinks });

/** A labelled link as its label, which opens only an http or https address. */
function labelledLink(text: string): InlineNode {
  const [, picture, label, target] = [...text.matchAll(LABELLED)][0]!;
  const shown = plainText([{ kind: "paragraph", children: parseInline(label!, undefined) }], "");
  return picture === "" && /^https?:\/\/[^\s]+$/iu.test(target!)
    ? { kind: "link", text: shown, href: target!, embeddable: false }
    : { kind: "text", text: shown };
}

/** The message marks read as Markdown: "__" is bold, and "||" hides nothing. */
function inlineOfNotes(nodes: readonly InlineNode[]): InlineNode[] {
  return nodes.flatMap((node): InlineNode[] => {
    if (node.kind === "atom") return [labelledLink(node.text)];
    if (node.kind !== "styled") return [node];
    const children = inlineOfNotes(node.children);
    if (node.style === "spoiler") return [{ kind: "text", text: "||" }, ...children, { kind: "text", text: "||" }];
    return [{ ...node, style: node.style === "underline" ? "bold" : node.style, children }];
  });
}

function blockOfNotes(block: BlockNode): BlockNode {
  if (block.kind === "code") return block;
  return block.kind === "quote"
    ? { kind: "quote", children: block.children.map(blockOfNotes) }
    : { kind: "paragraph", children: inlineOfNotes(block.children) };
}

function readInline(text: string): InlineNode[] {
  return inlineOfNotes(parseInline(text, findLabelledLinks));
}

/** The row of dashes under a table's header. */
function isTableRule(line: string | undefined): boolean {
  return line !== undefined && line.includes("|") && line.includes("-") && /^[\s|:-]+$/u.test(line);
}

function indentOf(space: string): number {
  return space.replaceAll("\t", "    ").length;
}

/** The blocks of `notes`, in reading order; text past the bound is not read. */
export function parseReleaseNotes(notes: string): NotesBlock[] {
  const lines = notes.slice(0, MAX_NOTES_CHARS).replace(/\r\n?/gu, "\n").split("\n");
  const blocks: NotesBlock[] = [];
  let flow: string[] = [];
  const flush = () => {
    const document = parser.parse(flow.join("\n")).map(blockOfNotes);
    flow = [];
    if (document.length > 0) blocks.push({ kind: "text", document });
  };

  /** Reads the list that begins at `index`; the line to go on from. */
  const readList = (index: number): number => {
    const lists: NotesList[] = [];
    let base = 0;
    // The item the next plain line continues, as its lines so far.
    let open: { item: NotesItem; lines: string[] } | null = null;
    const close = () => {
      if (open !== null) open.item.children = readInline(open.lines.join("\n"));
      open = null;
    };
    let at = index;
    for (; at < lines.length; at += 1) {
      const line = lines[at]!;
      const marker = MARKER.exec(line);
      if (marker !== null) {
        close();
        const ordered = marker[3] !== undefined;
        const indent = indentOf(marker[1]!);
        if (lists.length === 0) base = indent;
        const parent = indent >= base + NESTED_INDENT ? lists.at(-1)?.items.at(-1) : undefined;
        const siblings = parent?.lists ?? lists;
        let list = siblings.at(-1);
        if (list === undefined || list.ordered !== ordered) {
          list = { kind: "list", ordered, start: ordered ? Number(marker[3]) : 1, items: [] };
          siblings.push(list);
        }
        const item: NotesItem = { children: [], lists: [] };
        list.items.push(item);
        open = { item, lines: [marker[4]!] };
        continue;
      }
      if (line.trim() === "") {
        // A blank line ends the list unless another item follows it.
        close();
        if (lines[at + 1] !== undefined && MARKER.test(lines[at + 1]!)) continue;
        break;
      }
      // Only an indented line goes on with the item above it.
      if (open === null || !/^[ \t]/u.test(line)) break;
      (open as { lines: string[] }).lines.push(line.trim());
    }
    close();
    blocks.push(...lists);
    return at;
  };

  let index = 0;
  while (index < lines.length) {
    const line = lines[index]!;
    if (line.startsWith(FENCE)) {
      const end = lines.findIndex((other, at) => at > index && other.startsWith(FENCE));
      if (end > index) {
        flow.push(...lines.slice(index, end + 1));
        index = end + 1;
        continue;
      }
    }
    if (line.includes("|") && isTableRule(lines[index + 1])) {
      flush();
      index += 2;
      while (index < lines.length && lines[index]!.includes("|")) index += 1;
      continue;
    }
    const heading = HEADING.exec(line);
    const inline = heading === null && line.trimStart().startsWith("**") ? readInline(line.trim()) : null;
    const only = inline?.length === 1 ? inline[0]! : null;
    if (heading !== null || (only?.kind === "styled" && only.style === "bold")) {
      flush();
      const children = heading === null
        ? (only as Extract<InlineNode, { kind: "styled" }>).children
        : readInline(heading[1]!.replace(/[ \t]#+[ \t]*$/u, "").trim());
      if (children.length > 0) blocks.push({ kind: "heading", children });
      index += 1;
      continue;
    }
    if (MARKER.test(line)) {
      flush();
      index = readList(index);
      continue;
    }
    if (line.trim() === "") flush();
    else flow.push(line);
    index += 1;
  }
  flush();
  return blocks;
}
