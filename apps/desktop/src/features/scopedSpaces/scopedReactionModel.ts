// Space channel reactions (ADR 0055 plan slices S42a to S42d): the chips a
// message carries, the local toggle the chip bar shows while the backend
// confirms it, the picker's emoji and how the reactors tooltip names who
// reacted. Pure.

import type { ScopedReaction } from "../../bridge/scopedMessageDto";

/** The most chips one message carries (`MAX_SCOPED_REACTION_CHIPS` in hub-app). */
export const SCOPED_REACTION_CHIPS_MAX = 20;

/** How many reactors the tooltip names before "and N more". */
export const SCOPED_REACTORS_SHOWN = 8;

/**
 * The picker's emoji, six per row: the common reactions of comparable chat
 * apps. Written as escapes, so the source stays ASCII.
 */
export const SCOPED_REACTION_PICKER: readonly string[] = [
  "\u{1F44D}",
  "\u{2764}\u{FE0F}",
  "\u{1F602}",
  "\u{1F389}",
  "\u{1F62E}",
  "\u{1F622}",
  "\u{1F525}",
  "\u{1F64F}",
  "\u{1F440}",
  "\u{2705}",
  "\u{1F64C}",
  "\u{1F60D}",
  "\u{1F680}",
  "\u{1F4AF}",
  "\u{1F44F}",
  "\u{1F914}",
  "\u{1F605}",
  "\u{1F44B}",
  "\u{2615}",
  "\u{1F31F}",
  "\u{1F60E}",
  "\u{1F973}",
  "\u{1F4A1}",
  "\u{1F642}",
];

/** Columns of the picker's grid (arrow keys move by one, Up and Down by a row). */
export const SCOPED_REACTION_PICKER_COLUMNS = 6;

/**
 * The chips after the local account adds (`present`) or withdraws its
 * reaction with `emoji`. Idempotent: adding where the reader already
 * reacted, or withdrawing where it did not, changes nothing, so the same
 * call rolls back a failed toggle whatever arrived meanwhile. A new emoji
 * joins at the end, as the backend orders chips (first presented first),
 * and never past the chip limit; a chip whose count reaches zero goes.
 */
export function toggleScopedReaction(
  reactions: readonly ScopedReaction[],
  emoji: string,
  present: boolean,
): ScopedReaction[] {
  const index = reactions.findIndex((reaction) => reaction.emoji === emoji);
  const chip = index < 0 ? null : reactions[index];
  if (present) {
    if (chip === null) {
      if (reactions.length >= SCOPED_REACTION_CHIPS_MAX) return [...reactions];
      return [...reactions, { emoji, count: 1, reactedByMe: true }];
    }
    if (chip.reactedByMe) return [...reactions];
    return reactions.map((reaction, at) =>
      at === index ? { ...reaction, count: reaction.count + 1, reactedByMe: true } : reaction,
    );
  }
  if (chip === null || !chip.reactedByMe) return [...reactions];
  if (chip.count <= 1) return reactions.filter((_, at) => at !== index);
  return reactions.map((reaction, at) =>
    at === index ? { ...reaction, count: reaction.count - 1, reactedByMe: false } : reaction,
  );
}

/**
 * Who the reactors tooltip names (pure): the reader first when it reacted
 * (whether or not the backend's first page of reactors reached it), then
 * the others in the backend's order, at most `SCOPED_REACTORS_SHOWN`, and
 * how many more the chip counts beyond the names shown.
 */
export function reactorNames(
  accountIds: readonly string[],
  count: number,
  local: { accountId: string; reacted: boolean },
  nameOf: (accountId: string) => string,
): { names: string[]; more: number } {
  const others = accountIds.filter((accountId) => accountId !== local.accountId);
  const ordered = local.reacted ? [local.accountId, ...others] : others;
  const names = ordered.slice(0, SCOPED_REACTORS_SHOWN).map(nameOf);
  return { names, more: Math.max(0, count - names.length) };
}
