// Changing the draft from outside the keyboard (a picked @mention, an emoji, a paste kept as text) and
// putting the caret where the change ends. The input is controlled, so a new value moves its caret to
// the end; the caret is set once the new value is in the field, and focus returns to the input.

import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";

/** The selection of an input at this moment, or the end of `value` where it has none. */
export function currentSelection(input: HTMLTextAreaElement | null, value: string): { start: number; end: number } {
  if (input === null) return { start: value.length, end: value.length };
  return { start: input.selectionStart ?? value.length, end: input.selectionEnd ?? value.length };
}

/**
 * Returns `edit(next, caret)`: sets the draft to `next` and, once the field shows it, focuses the
 * input with the caret at `caret`. `onEdited` hears the new draft (the typing signal).
 */
export function useDraftEditor(
  inputRef: RefObject<HTMLTextAreaElement | null>,
  setValue: (next: string) => void,
  onEdited?: (next: string) => void,
): (next: string, caret: number) => void {
  const pending = useRef<{ value: string; caret: number } | null>(null);
  const edited = useRef(onEdited);
  edited.current = onEdited;

  // After every commit: a change to the value the field already shows re-renders nothing else.
  useLayoutEffect(() => {
    const change = pending.current;
    const input = inputRef.current;
    if (change === null || input === null) return;
    pending.current = null;
    // Something else set the draft meanwhile: the caret belongs to a value that is gone.
    if (input.value !== change.value) return;
    input.focus({ preventScroll: true });
    input.setSelectionRange(change.caret, change.caret);
  });

  return useCallback(
    (next, caret) => {
      pending.current = { value: next, caret };
      setValue(next);
      edited.current?.(next);
    },
    [setValue],
  );
}
