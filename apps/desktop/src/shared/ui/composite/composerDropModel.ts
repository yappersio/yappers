// What a drag carries into a composer (a text from another app, or files) and what a dropped text
// does to the draft. Pure: the composer reads the data transfer and the owner writes the draft.

import { characterLength } from "../../format/textLimits";

/** Whether the drag carries files (`DataTransfer.types` is all a dragover may read). */
export function dragHasFiles(data: Pick<DataTransfer, "types">): boolean {
  return Array.from(data.types).includes("Files");
}

/** Whether the drag carries text the composer may insert. */
export function dragHasText(data: Pick<DataTransfer, "types">): boolean {
  const types = Array.from(data.types);
  return types.includes("text/plain") || types.includes("text/uri-list");
}

/**
 * The text a drop carries: `text/plain` as it is; failing that, the lines of `text/uri-list`, whose
 * `#` lines are comments (RFC 2483). A list of links becomes their lines, never a markup fragment.
 */
export function droppedText(data: Pick<DataTransfer, "getData">): string {
  const plain = data.getData("text/plain");
  if (plain.length > 0) return plain;
  return data.getData("text/uri-list")
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"))
    .join("\n");
}

/**
 * The text a composer takes from a drop: none when the drop carries files (the tray takes those,
 * even when their names or paths also come as text), and none when it carries no text.
 */
export function droppedComposerText(
  data: { readonly files: ArrayLike<unknown> } & Pick<DataTransfer, "getData">,
): string | null {
  if (data.files.length > 0) return null;
  const text = droppedText(data);
  return text.length === 0 ? null : text;
}

/** `text` cut to at most `max` Unicode scalar values, never splitting one. */
export function clampCharacters(text: string, max: number): string {
  if (!Number.isFinite(max) || max <= 0) return "";
  let count = 0;
  let end = 0;
  for (const character of text) {
    if (count >= max) break;
    count += 1;
    end += character.length;
  }
  return text.slice(0, end);
}

/**
 * `text` written over the selection: the new draft, and the caret after it. Empty text changes
 * nothing. With `maxLength`, the insertion is cut to the room left (the selection's own characters
 * count as free), and a draft already at the bound takes nothing.
 */
export function insertDroppedText(
  value: string,
  text: string,
  selectionStart: number,
  selectionEnd: number,
  maxLength?: number,
): { value: string; caret: number } | null {
  if (text.length === 0) return null;
  const from = Math.min(Math.max(selectionStart, 0), value.length);
  const to = Math.min(Math.max(selectionEnd, from), value.length);
  let insertion = text;
  if (maxLength !== undefined) {
    const room = Math.max(0, maxLength - characterLength(value.slice(0, from) + value.slice(to)));
    if (room === 0) return null;
    insertion = clampCharacters(text, room);
    if (insertion.length === 0) return null;
  }
  return { value: value.slice(0, from) + insertion + value.slice(to), caret: from + insertion.length };
}
