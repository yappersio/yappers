// Reading a parsed message for what it holds: its addresses and atoms in order, and its text
// without the marks. Pure, over `markupTypes.ts`.

import type { BlockNode, InlineNode, MarkupDocument } from "./markupTypes";

export type LinkNode = Extract<InlineNode, { kind: "link" }>;
export type AtomNode = Extract<InlineNode, { kind: "atom" }>;

function visitInline(
  nodes: readonly InlineNode[],
  visit: (node: InlineNode) => void,
  intoSpoilers: boolean,
): void {
  for (const node of nodes) {
    visit(node);
    if (node.kind !== "styled") continue;
    if (node.style === "spoiler" && !intoSpoilers) continue;
    visitInline(node.children, visit, intoSpoilers);
  }
}

function visitBlocks(
  blocks: readonly BlockNode[],
  visit: (node: InlineNode) => void,
  intoSpoilers: boolean,
): void {
  for (const block of blocks) {
    if (block.kind === "paragraph") visitInline(block.children, visit, intoSpoilers);
    else if (block.kind === "quote") visitBlocks(block.children, visit, intoSpoilers);
  }
}

/**
 * The addresses of a message in reading order. Those inside a spoiler are left out: a preview
 * of one would show what the spoiler hides. None sits in code, which is never read for them.
 */
export function collectLinks(document: MarkupDocument): LinkNode[] {
  const links: LinkNode[] = [];
  visitBlocks(
    document,
    (node) => {
      if (node.kind === "link") links.push(node);
    },
    false,
  );
  return links;
}

/** The atoms of one kind in reading order; those inside a spoiler are left out, as for links. */
export function collectAtoms(document: MarkupDocument, tag: string): AtomNode[] {
  const atoms: AtomNode[] = [];
  visitBlocks(
    document,
    (node) => {
      if (node.kind === "atom" && node.tag === tag) atoms.push(node);
    },
    false,
  );
  return atoms;
}

/** Whether the message is nothing but one atom of `tag` (and white space). */
export function isOnlyAtom(document: MarkupDocument, tag: string): boolean {
  if (document.length !== 1) return false;
  const [block] = document;
  if (block?.kind !== "paragraph") return false;
  const meaningful = block.children.filter(
    (node) => node.kind !== "text" || node.text.trim() !== "",
  );
  return meaningful.length === 1 && meaningful[0]?.kind === "atom" && meaningful[0].tag === tag;
}

function inlineText(nodes: readonly InlineNode[], spoiler: string): string {
  let text = "";
  for (const node of nodes) {
    switch (node.kind) {
      case "styled":
        text += node.style === "spoiler" ? spoiler : inlineText(node.children, spoiler);
        break;
      case "text":
      case "code":
      case "link":
      case "atom":
        text += node.text;
        break;
    }
  }
  return text;
}

function blockText(block: BlockNode, spoiler: string): string {
  switch (block.kind) {
    case "paragraph":
      return inlineText(block.children, spoiler);
    case "quote":
      return block.children.map((child) => blockText(child, spoiler)).join("\n");
    case "code":
      return block.text;
  }
}

/**
 * The text of a message without its marks, one line per block: a styled run is its words, a
 * spoiler is `spoiler` (a line that quotes a message must not tell what it hides).
 */
export function plainText(document: MarkupDocument, spoiler: string): string {
  return document.map((block) => blockText(block, spoiler)).join("\n");
}
