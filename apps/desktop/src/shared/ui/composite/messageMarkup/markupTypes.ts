// The syntax tree of a message's text (test round 1, T21). The stored text stays plain: this tree
// is only what the reader sees, built by `markupParser.ts` and drawn by `MessageMarkup.tsx`. It
// holds no HTML and no element: every leaf is a string that the renderer puts into a text node, so
// nothing a member writes can become markup of the page.

/** What a run of text is styled as. */
export type InlineStyle = "bold" | "italic" | "underline" | "strike" | "spoiler";

export type InlineNode =
  | { kind: "text"; text: string }
  | { kind: "styled"; style: InlineStyle; children: readonly InlineNode[] }
  /** `code`: markup inside it is never read. */
  | { kind: "code"; text: string }
  /**
   * An http, https or www address. `text` is the address as it was written, always what shows
   * (never a label); `href` is the address that opens, with its scheme (https for a bare www).
   * `embeddable` is false for an address written in angle brackets, which asks for no preview.
   */
  | { kind: "link"; text: string; href: string; embeddable: boolean }
  /** A stretch the caller recognised (`TextAtom`): `text` is all of it, `tag` the caller's word. */
  | { kind: "atom"; tag: string; text: string };

export type BlockNode =
  | { kind: "paragraph"; children: readonly InlineNode[] }
  | { kind: "quote"; children: readonly BlockNode[] }
  /** A fenced block: `language` is the word after the opening fence, when there was one. */
  | { kind: "code"; language: string | null; text: string };

/** A message's blocks, in reading order. */
export type MarkupDocument = readonly BlockNode[];

/**
 * A stretch of a paragraph's text that the caller knows and the parser must keep whole, never
 * scanning it for markup (a Space invite link: its letters include the underscore and the hyphen,
 * which are also markup). `start` and `end` index the text handed to `findAtoms`, `start`
 * inclusive.
 */
export interface TextAtom {
  start: number;
  end: number;
  tag: string;
}
