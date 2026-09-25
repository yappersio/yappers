// The select's keyboard model (design-system 6.16, APG select-only
// combobox): pure functions from a key and the current state to what the
// select does. DOM focus never leaves the trigger; the highlighted option is
// virtual focus (`aria-activedescendant`). Arrow keys never change the value
// while closed; open, the highlight moves without wrapping and skips disabled
// options; typeahead keeps a 500 ms buffer and cycles when one character
// repeats; matching is locale-aware and diacritic-insensitive.

export interface SelectModelOption {
  label: string;
  disabled?: boolean;
}

export interface SelectKey {
  key: string;
  altKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
}

export interface Typeahead {
  buffer: string;
  /** When the buffer last grew, in `performance.now()` milliseconds. */
  at: number;
}

export type SelectAction =
  /** Open with this option highlighted (-1: nothing to highlight). */
  | { type: "open"; highlighted: number }
  | { type: "highlight"; highlighted: number }
  /** Commit this option and close; `keepKey` lets Tab move focus on. */
  | { type: "commit"; index: number; keepKey: boolean }
  | { type: "close" }
  | { type: "none" };

export interface SelectKeyResult {
  action: SelectAction;
  typeahead: Typeahead;
  /** Whether the key's default is prevented. */
  handled: boolean;
}

/** Typeahead characters reset after this much quiet (logic timer, not a duration). */
export const TYPEAHEAD_RESET_MS = 500;
/** PageUp and PageDown move by this many options. */
export const SELECT_PAGE_SIZE = 10;

export const EMPTY_TYPEAHEAD: Typeahead = { buffer: "", at: 0 };

export function firstEnabled(options: readonly SelectModelOption[]): number {
  return options.findIndex((option) => option.disabled !== true);
}

export function lastEnabled(options: readonly SelectModelOption[]): number {
  for (let index = options.length - 1; index >= 0; index -= 1) {
    if (options[index]?.disabled !== true) return index;
  }
  return -1;
}

/**
 * Moves `delta` enabled options from `from` without wrapping; stops at the
 * last enabled option in that direction (a page move lands on the nearest
 * enabled option at or before its target).
 */
export function stepEnabled(options: readonly SelectModelOption[], from: number, delta: number): number {
  if (options.length === 0) return -1;
  if (from < 0) return delta > 0 ? firstEnabled(options) : lastEnabled(options);
  const direction = delta > 0 ? 1 : -1;
  let remaining = Math.abs(delta);
  let current = from;
  for (let index = from + direction; index >= 0 && index < options.length && remaining > 0; index += direction) {
    if (options[index]?.disabled === true) continue;
    current = index;
    remaining -= 1;
  }
  return current;
}

function isPrintable(key: SelectKey): boolean {
  return key.key.length === 1 && !key.ctrlKey && !key.metaKey && !key.altKey;
}

/** A prefix test that ignores case and diacritics in the given collator's locale. */
export function startsWithText(label: string, prefix: string, collator: Intl.Collator): boolean {
  const head = label.trimStart().slice(0, prefix.length);
  return head.length === prefix.length && collator.compare(head, prefix) === 0;
}

/**
 * Advances the typeahead with one character and finds the option it names:
 * a growing buffer searches from the current option (inclusive); a buffer of
 * one repeated character cycles through the options starting with it.
 */
export function typeaheadStep(
  options: readonly SelectModelOption[],
  typeahead: Typeahead,
  char: string,
  now: number,
  from: number,
  collator: Intl.Collator,
): { index: number; typeahead: Typeahead } {
  const fresh = now - typeahead.at > TYPEAHEAD_RESET_MS ? "" : typeahead.buffer;
  const buffer = fresh + char;
  const next: Typeahead = { buffer, at: now };
  const repeated = [...buffer].every((letter) => collator.compare(letter, char) === 0);
  const query = repeated ? char : buffer;
  const start = repeated ? from + 1 : Math.max(from, 0);
  const count = options.length;
  for (let offset = 0; offset < count; offset += 1) {
    const index = (((start + offset) % count) + count) % count;
    const option = options[index];
    if (option !== undefined && option.disabled !== true && startsWithText(option.label, query, collator)) {
      return { index, typeahead: next };
    }
  }
  return { index: -1, typeahead: next };
}

/** A key on the closed trigger. `selected` is the committed option's index (-1 when none). */
export function closedSelectKey(
  options: readonly SelectModelOption[],
  key: SelectKey,
  selected: number,
  typeahead: Typeahead,
  now: number,
  collator: Intl.Collator,
): SelectKeyResult {
  const atSelected = selected >= 0 && options[selected]?.disabled !== true ? selected : firstEnabled(options);
  const result = (action: SelectAction, next = typeahead): SelectKeyResult => ({
    action,
    typeahead: next,
    handled: action.type !== "none",
  });
  switch (key.key) {
    case "Enter":
    case "ArrowDown":
      return result({ type: "open", highlighted: atSelected });
    case " ":
      if (typeahead.buffer !== "" && now - typeahead.at <= TYPEAHEAD_RESET_MS) break;
      return result({ type: "open", highlighted: atSelected });
    case "ArrowUp":
      return result({ type: "open", highlighted: firstEnabled(options) });
    case "Home":
      return result({ type: "open", highlighted: firstEnabled(options) });
    case "End":
      return result({ type: "open", highlighted: lastEnabled(options) });
  }
  if (!isPrintable(key)) return result({ type: "none" });
  const step = typeaheadStep(options, typeahead, key.key, now, selected, collator);
  return result({ type: "open", highlighted: step.index >= 0 ? step.index : atSelected }, step.typeahead);
}

/** A key while the list is open, with `highlighted` the virtual focus. */
export function openSelectKey(
  options: readonly SelectModelOption[],
  key: SelectKey,
  highlighted: number,
  typeahead: Typeahead,
  now: number,
  collator: Intl.Collator,
): SelectKeyResult {
  const result = (action: SelectAction, next = typeahead, handled = action.type !== "none"): SelectKeyResult => ({
    action,
    typeahead: next,
    handled,
  });
  const commit = (keepKey: boolean): SelectAction =>
    highlighted >= 0 && options[highlighted]?.disabled !== true
      ? { type: "commit", index: highlighted, keepKey }
      : { type: "close" };
  if (key.altKey && key.key === "ArrowUp") return result(commit(false));
  switch (key.key) {
    case "ArrowDown":
      return result({ type: "highlight", highlighted: stepEnabled(options, highlighted, 1) });
    case "ArrowUp":
      return result({ type: "highlight", highlighted: stepEnabled(options, highlighted, -1) });
    case "Home":
      return result({ type: "highlight", highlighted: firstEnabled(options) });
    case "End":
      return result({ type: "highlight", highlighted: lastEnabled(options) });
    case "PageDown":
      return result({ type: "highlight", highlighted: stepEnabled(options, highlighted, SELECT_PAGE_SIZE) });
    case "PageUp":
      return result({ type: "highlight", highlighted: stepEnabled(options, highlighted, -SELECT_PAGE_SIZE) });
    case "Enter":
      return result(commit(false));
    case "Tab":
      // Tab commits and lets focus move on: the default is kept.
      return result(commit(true), typeahead, false);
    case "Escape":
      return result({ type: "close" });
    case " ":
      if (typeahead.buffer !== "" && now - typeahead.at <= TYPEAHEAD_RESET_MS) break;
      return result(commit(false));
  }
  if (!isPrintable(key)) return result({ type: "none" });
  const step = typeaheadStep(options, typeahead, key.key, now, highlighted, collator);
  return result(
    step.index >= 0 ? { type: "highlight", highlighted: step.index } : { type: "none" },
    step.typeahead,
    true,
  );
}
