// What a paste into the composer does (test round 1, X4 and the long text as a file). A pasted image
// or file joins the tray as an attachment; a text that takes the draft over 2,000 characters is
// offered as a "message.txt" file instead of as text; any other text pastes as the field pastes it.
// Pure: the composer's hook reads the clipboard and acts on the route.

/** A paste that takes the draft over this many characters offers to send it as a file. */
export const LONG_TEXT_CHARS = 2_000;

/** The name of the file a long text is sent as. */
export const LONG_TEXT_FILE_NAME = "message.txt";

/** What the route needs to know of a pasted file. */
export interface PastedFileFacts {
  name: string;
  type: string;
  size: number;
}

export type PasteRoute<File extends PastedFileFacts> =
  /** The files join the tray, and the text (if any) is not pasted. */
  | { kind: "files"; files: File[] }
  /**
   * The text takes the draft over the threshold: the reader chooses between a file and text.
   * `next` is the draft the paste would make.
   */
  | { kind: "long-text"; text: string; next: string }
  /** The field pastes it as it always did. */
  | { kind: "text" };

export interface PasteFacts<File extends PastedFileFacts> {
  files: readonly File[];
  /** The clipboard's plain text; empty when it holds none. */
  text: string;
  /** The draft now, and the selection the paste replaces. */
  value: string;
  selectionStart: number;
  selectionEnd: number;
}

/** `value` with `text` in place of the selection, which is clamped to the value. */
export function draftAfterPaste(value: string, text: string, selectionStart: number, selectionEnd: number): string {
  const from = Math.min(Math.max(selectionStart, 0), value.length);
  const to = Math.min(Math.max(selectionEnd, from), value.length);
  return value.slice(0, from) + text + value.slice(to);
}

/** `text` written over the selection: the new draft, and the caret after the text. */
export function insertText(
  value: string,
  text: string,
  selectionStart: number,
  selectionEnd: number,
): { value: string; caret: number } {
  const from = Math.min(Math.max(selectionStart, 0), value.length);
  return { value: draftAfterPaste(value, text, selectionStart, selectionEnd), caret: from + text.length };
}

function isImage(file: Pick<PastedFileFacts, "type">): boolean {
  return file.type.startsWith("image/");
}

/**
 * Where a paste goes. Files win, unless the clipboard holds text and only pictures of it (a
 * spreadsheet or a document copied with an image of its cells, which the reader means as text).
 * A text that takes the draft over `LONG_TEXT_CHARS` asks first (`longText`: whether the composer
 * can send a file at all); a draft that is over it already, kept as text by choice, takes a small
 * paste without asking again, and a paste that is long by itself asks every time.
 */
export function routePaste<File extends PastedFileFacts>(
  facts: PasteFacts<File>,
  longText: boolean,
): PasteRoute<File> {
  const { files, text } = facts;
  if (files.length > 0 && !(text.trim().length > 0 && files.every(isImage))) {
    return { kind: "files", files: [...files] };
  }
  if (!longText || text.length === 0) return { kind: "text" };
  const next = draftAfterPaste(facts.value, text, facts.selectionStart, facts.selectionEnd);
  const takesItOver =
    next.length > LONG_TEXT_CHARS &&
    (facts.value.length <= LONG_TEXT_CHARS || text.length > LONG_TEXT_CHARS);
  return takesItOver ? { kind: "long-text", text, next } : { kind: "text" };
}

const EXTENSIONS: Readonly<Record<string, string>> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/bmp": "bmp",
  "image/svg+xml": "svg",
  "text/plain": "txt",
  "application/pdf": "pdf",
};

/** The name a pasted file goes by: its own, else one made from its type ("image.png"). */
export function pastedFileName(file: Pick<PastedFileFacts, "name" | "type">): string {
  const own = file.name.trim();
  if (own.length > 0) return own;
  const extension = EXTENSIONS[file.type.toLowerCase()];
  const stem = isImage(file) ? "image" : "pasted";
  return extension === undefined ? `${stem}-file` : `${stem}.${extension}`;
}
