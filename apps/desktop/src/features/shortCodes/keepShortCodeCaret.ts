// The caret of a short code field (test round 1, B1). A field that reformats what is typed
// (`formatShortCodeInput`: uppercase, one dash between the groups) gets its whole text set again
// by the framework when the formatting changed it, and setting a field's text puts its caret at
// the end -- so a character typed or deleted in the middle of a code sent the caret to the end.
// `keepShortCodeCaret`, called from the field's change handler once the new text was handed on,
// puts the caret back beside the edit (`shortCodeCaret` says where) as soon as the framework is
// done, before anything is painted.

import { shortCodeCaret } from "./shortCode";

/** The part of a text field this touches (an `<input>` or a `<textarea>`). */
export interface CaretField {
  readonly value: string;
  readonly selectionStart: number | null;
  readonly selectionEnd: number | null;
  readonly isConnected: boolean;
  setSelectionRange(start: number, end: number): void;
}

/**
 * Keeps `field`'s caret at the edit. Reads the text and the caret now, and once the pending
 * updates have run, sets the caret where `shortCodeCaret` puts it if the field is still in the
 * page and still has the focus (a caret in a field the person left is not theirs to move) and the
 * caret is not there already. `focused` names the element that has the focus.
 */
export function keepShortCodeCaret(
  field: CaretField,
  focused: () => unknown = () => document.activeElement,
): void {
  const typed = field.value;
  const caret = field.selectionStart;
  if (caret === null) return;
  queueMicrotask(() => {
    if (!field.isConnected || focused() !== field) return;
    const place = shortCodeCaret(typed, caret, field.value);
    if (field.selectionStart !== place || field.selectionEnd !== place) {
      field.setSelectionRange(place, place);
    }
  });
}
