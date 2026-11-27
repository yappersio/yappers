// The pure rules of the Space word filter's UI (test round 1, T34b): what a word may be and how it
// is typed, the edits a rule takes, what differs from the saved rule, what a save would remove, and
// how long a held message still waits. No React, no store, no bridge calls, so every rule is a table
// the tests walk. The protocol's own bounds (`bridge/scopedWordFilterBridge.ts`) are the ones used.

import type { ScopedAutoModReason } from "../../bridge/scopedAutoModBridge";
import {
  SCOPED_WORD_FILTER_ENTRY_BYTES,
  SCOPED_WORD_FILTER_LISTS,
  SCOPED_WORD_FILTER_MAX_ENTRIES,
  SCOPED_WORD_FILTER_MAX_HOLD_DAYS,
  type ScopedWordFilterAction,
  type ScopedWordFilterEntry,
  type ScopedWordFilterList,
  type ScopedWordFilterRule,
} from "../../bridge/scopedWordFilterBridge";

const UTF8 = new TextEncoder();

const DAY_MS = 24 * 60 * 60 * 1_000;
const HOUR_MS = 60 * 60 * 1_000;
const MINUTE_MS = 60 * 1_000;

// -- The matched words in a held message ---------------------------------------------------------

/** A word folded as the filter folds it, near enough to find it in the text: case, diacritics, repeated letters. */
function foldWord(word: string): string {
  return word
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .replace(/\u0131/g, "i")
    .toLocaleLowerCase("en")
    .replace(/(\p{L})\1+/gu, "$1");
}

export interface TextSegment {
  text: string;
  /** The segment is a word a filter entry matched. */
  hit: boolean;
}

/**
 * `body` cut into the plain runs and the words that `entries` (labels: `word`, or `salak*` for a
 * prefix) matched, to draw the matched words marked (0.0.1 test #51). Matching is the filter's
 * own, folded near enough to find the word; one the filter caught through a look-alike letter may
 * stay unmarked, which the "Matched" line still names. Pure.
 */
export function highlightMatches(body: string, entries: readonly string[]): TextSegment[] {
  const wanted = entries
    .map((label) => {
      const prefix = label.endsWith("*");
      return { word: foldWord(prefix ? label.slice(0, -1) : label), prefix };
    })
    .filter((entry) => entry.word.length > 0);
  if (wanted.length === 0) return body.length === 0 ? [] : [{ text: body, hit: false }];
  const segments: TextSegment[] = [];
  let last = 0;
  for (const match of body.matchAll(/[\p{L}\p{N}]+/gu)) {
    const folded = foldWord(match[0]);
    const hit = wanted.some((entry) => (entry.prefix ? folded.startsWith(entry.word) : folded === entry.word));
    if (!hit) continue;
    const start = match.index ?? 0;
    if (start > last) segments.push({ text: body.slice(last, start), hit: false });
    segments.push({ text: match[0], hit: true });
    last = start + match[0].length;
  }
  if (last < body.length) segments.push({ text: body.slice(last), hit: false });
  return segments;
}

// -- What a word may be -------------------------------------------------------------------------

/** Why a typed word is not one the protocol admits (or cannot join the list); each has its line. */
export type EntryProblem =
  | "empty"
  /** A `*` anywhere but the end: only a prefix entry (`spam*`) may carry one. */
  | "star"
  | "too_long"
  | "control"
  /** No letter and no digit: nothing a word match could hold on to. */
  | "no_letter"
  | "duplicate"
  | "limit";

/** The word's length in UTF-8 bytes, which the protocol limits (64). */
export function entryBytes(text: string): number {
  return UTF8.encode(text).byteLength;
}

/** Why `label` (a word, or a word with a final `*` for a prefix entry) is not admitted, else `null`. */
export function entryLabelProblem(label: string): EntryProblem | null {
  const trimmed = label.trim();
  if (trimmed.length === 0) return "empty";
  const body = (trimmed.endsWith("*") ? trimmed.slice(0, -1) : trimmed).trim();
  if (body.includes("*")) return "star";
  if (body.length === 0) return "empty";
  if (/\p{Cc}/u.test(body)) return "control";
  if (entryBytes(body) > SCOPED_WORD_FILTER_ENTRY_BYTES) return "too_long";
  if (!/[\p{Alphabetic}\p{N}]/u.test(body)) return "no_letter";
  return null;
}

/** The words typed in one field: split at commas, semicolons and line breaks, trimmed, none empty. */
export function parseEntryLabels(input: string): string[] {
  return input
    .split(/[,;\n\r]+/u)
    .map((label) => label.trim())
    .filter((label) => label.length > 0);
}

/** Two entries are the same word when their text folds alike and they match the same way. */
export function entryKey(entry: Pick<ScopedWordFilterEntry, "text" | "matchMode">): string {
  return `${entry.matchMode}:${entry.text.normalize("NFKC").toLowerCase()}`;
}

/** The entry `label` names with `action`; the caller has checked it with {@link entryLabelProblem}. */
function entryOf(label: string, action: ScopedWordFilterAction): ScopedWordFilterEntry {
  const trimmed = label.trim();
  const prefix = trimmed.endsWith("*");
  const text = (prefix ? trimmed.slice(0, -1) : trimmed).trim();
  return { text, matchMode: prefix ? "prefix" : "word", action };
}

export interface EntryFailure {
  label: string;
  problem: EntryProblem;
}

export interface AddOutcome {
  rule: ScopedWordFilterRule;
  /** How many of the typed words joined the list. */
  added: number;
  /** The words that did not, with why, in the order typed. */
  failures: EntryFailure[];
}

/**
 * Adds every word `labels` names to the end of `rule`'s list with `action`. A word that is invalid,
 * already listed (as the same match) or past the list's limit is left out with its reason; the others
 * still join, so a pasted list loses only what cannot be used.
 */
export function addEntries(
  rule: ScopedWordFilterRule,
  labels: readonly string[],
  action: ScopedWordFilterAction,
): AddOutcome {
  const entries = [...rule.entries];
  const known = new Set(entries.map(entryKey));
  const failures: EntryFailure[] = [];
  let added = 0;
  for (const label of labels) {
    const problem = entryLabelProblem(label);
    if (problem !== null) {
      failures.push({ label, problem });
      continue;
    }
    const entry = entryOf(label, action);
    if (known.has(entryKey(entry))) {
      failures.push({ label, problem: "duplicate" });
      continue;
    }
    if (entries.length >= SCOPED_WORD_FILTER_MAX_ENTRIES) {
      failures.push({ label, problem: "limit" });
      continue;
    }
    known.add(entryKey(entry));
    entries.push(entry);
    added += 1;
  }
  return { rule: { ...rule, entries }, added, failures };
}

export function removeEntry(rule: ScopedWordFilterRule, index: number): ScopedWordFilterRule {
  return { ...rule, entries: rule.entries.filter((_, position) => position !== index) };
}

/** The action a built-in list has in `rule`; `null` while it is off. */
export function presetAction(
  rule: ScopedWordFilterRule,
  list: ScopedWordFilterList,
): ScopedWordFilterAction | null {
  return rule.presets.find((preset) => preset.list === list)?.action ?? null;
}

/** `rule` with the list `list` doing `action`, or off (`null`); the lists stay in the protocol's order. */
export function withPreset(
  rule: ScopedWordFilterRule,
  list: ScopedWordFilterList,
  action: ScopedWordFilterAction | null,
): ScopedWordFilterRule {
  const others = rule.presets.filter((preset) => preset.list !== list);
  const presets = action === null ? others : [...others, { list, action }];
  presets.sort(
    (left, right) =>
      SCOPED_WORD_FILTER_LISTS.indexOf(left.list) - SCOPED_WORD_FILTER_LISTS.indexOf(right.list),
  );
  return { ...rule, presets };
}

/** Whether `days` is a hold time the protocol admits: a whole number of days, 1 to 90. */
export function holdDaysValid(days: number): boolean {
  return Number.isInteger(days) && days >= 1 && days <= SCOPED_WORD_FILTER_MAX_HOLD_DAYS;
}

// -- What differs from the saved rule -----------------------------------------------------------

export function sameRule(left: ScopedWordFilterRule, right: ScopedWordFilterRule): boolean {
  return (
    left.holdDays === right.holdDays &&
    left.entries.length === right.entries.length &&
    left.entries.every((entry, index) => {
      const other = right.entries[index];
      return (
        other !== undefined &&
        entry.text === other.text &&
        entry.matchMode === other.matchMode &&
        entry.action === other.action
      );
    }) &&
    left.presets.length === right.presets.length &&
    left.presets.every((preset) => presetAction(right, preset.list) === preset.action)
  );
}

export interface RuleRemoval {
  /** Listed words the new rule no longer lists. */
  words: number;
  /** Built-in lists the new rule switches off. */
  lists: number;
}

/** What saving `next` over `saved` would stop filtering: words gone from the list, lists switched off. */
export function removedByRule(saved: ScopedWordFilterRule, next: ScopedWordFilterRule): RuleRemoval {
  const kept = new Set(next.entries.map(entryKey));
  return {
    words: saved.entries.filter((entry) => !kept.has(entryKey(entry))).length,
    lists: saved.presets.filter((preset) => presetAction(next, preset.list) === null).length,
  };
}

/** The list's words grouped by action, each with its place in the list (for removing it). */
export function groupEntries(
  rule: ScopedWordFilterRule,
): Record<ScopedWordFilterAction, { entry: ScopedWordFilterEntry; index: number }[]> {
  const groups: Record<ScopedWordFilterAction, { entry: ScopedWordFilterEntry; index: number }[]> = {
    mask: [],
    hold: [],
    block: [],
  };
  rule.entries.forEach((entry, index) => groups[entry.action].push({ entry, index }));
  return groups;
}

// -- Held messages ------------------------------------------------------------------------------

export type TimeLeft =
  | { unit: "days" | "hours" | "minutes"; count: number }
  | { unit: "soon" | "expired"; count: 0 };

/** How long a held message still waits at `now`, in the largest whole unit; it never rounds up. */
export function timeLeft(expiresAtMs: number, now: number): TimeLeft {
  const left = expiresAtMs - now;
  if (left <= 0) return { unit: "expired", count: 0 };
  if (left >= DAY_MS) return { unit: "days", count: Math.floor(left / DAY_MS) };
  if (left >= HOUR_MS) return { unit: "hours", count: Math.floor(left / HOUR_MS) };
  if (left >= MINUTE_MS) return { unit: "minutes", count: Math.floor(left / MINUTE_MS) };
  return { unit: "soon", count: 0 };
}

/** The entries that held a message, as a sentence lists them. */
export function entriesText(entries: readonly string[]): string {
  return entries.join(", ");
}

/**
 * The word-filter entries and AutoMod reasons that held or refused a text, as one list for a
 * sentence. `words` names each reason in the reader's language.
 */
export function reviewLabels(
  entries: readonly string[],
  reasons: readonly ScopedAutoModReason[],
  words: Record<ScopedAutoModReason, string>,
): string[] {
  return [...entries, ...reasons.map((reason) => words[reason])];
}

/** Who may delete a held message: its author, and holders of `delete_others_messages`. */
export function canDeleteHeld(
  authorAccountId: string,
  localAccountId: string,
  canDeleteOthers: boolean,
): boolean {
  return authorAccountId === localAccountId || canDeleteOthers;
}
