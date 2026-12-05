/**
 * Whether the composer still holds what was just sent (pure). A phone keyboard that is composing a
 * word can add a line break or re-commit the word right after Enter, so the field is not always
 * byte-equal to what was submitted; text that differs only in its outer whitespace is the sent
 * message still sitting there, and clears. Anything typed beyond that is the next message's and stays.
 */
export function holdsSentDraft(submitted: string, current: string): boolean {
  return current === submitted || (submitted.trim().length > 0 && current.trim() === submitted.trim());
}
