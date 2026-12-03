// @mention suggestions (test round 1, T22). Typing "@" and letters in the composer offers the people
// who can be mentioned; picking one writes "@" and their name, which is all a mention is (message
// text is plain text, `app/notifications/mentions.ts` finds the mention again by that name). Pure.

import { fold, WORD_BEFORE } from "../../app/notifications/mentions";
import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";

/** The longest query looked for after an "@": a name, with room for a second word. */
export const MENTION_QUERY_MAX = 40;

/** How many suggestions the list shows. */
export const MENTION_LIST_MAX = 8;

/** Someone who can be mentioned. */
export interface MentionCandidate {
  accountId: string;
  /** What a mention writes after the "@": the name the reader sees the person under. */
  name: string;
  /** Online now; null where the app does not know (a DM shows no presence; a Space's has not answered). */
  online: boolean | null;
  /** The account declares itself automated: the row shows a BOT badge. */
  bot?: boolean;
  /** An AI model operates the bot: an AI badge follows the BOT badge. */
  ai?: boolean;
}

/** The "@" being typed: `[start, end)` holds it and what follows it, `query` the letters after the "@". */
export interface MentionToken {
  start: number;
  end: number;
  query: string;
}

const WORD_CHARACTER = /[\p{L}\p{N}_]/u;

/**
 * The mention being typed at `caret`, or null. The "@" opens one when nothing that belongs to a word
 * stands before it (an address such as "mail@caner.test" is none), the letters after it hold no line
 * break and start with no space, and there are at most `MENTION_QUERY_MAX` of them. A name may have
 * a space in it, so the query goes on across spaces; the list closes itself when nothing matches.
 * The word the caret stands in is taken whole, so picking a name replaces all of it.
 */
export function findMentionToken(value: string, caret: number): MentionToken | null {
  if (caret < 1 || caret > value.length) return null;
  const from = Math.max(0, caret - MENTION_QUERY_MAX - 1);
  const at = value.slice(from, caret).lastIndexOf("@");
  if (at < 0) return null;
  const start = from + at;
  const query = value.slice(start + 1, caret);
  if (query.length > MENTION_QUERY_MAX || /[\n\r]/u.test(query) || /^\s/u.test(query)) return null;
  if (start > 0 && WORD_BEFORE.test(value.slice(0, start))) return null;
  let end = caret;
  while (end < value.length && WORD_CHARACTER.test(value[end] ?? "")) end += 1;
  return { start, end, query };
}

/**
 * The people `query` (the letters typed after the "@") points at, at most `limit`, best first: those
 * whose name begins with it, then those with a later word that does; online ones before the rest;
 * then by name. Case, accents and the Turkish dotless i are folded as mention detection folds them,
 * so a typed "cagri" finds a name written with a cedilla and a breve. An empty query lists everyone.
 */
export function mentionMatches(
  candidates: readonly MentionCandidate[],
  query: string,
  limit: number = MENTION_LIST_MAX,
): MentionCandidate[] {
  const needle = fold(query);
  // Only the best `limit` are kept, in order: a keystroke in a Space of thousands sorts a handful.
  const best: RankedCandidate[] = [];
  for (const candidate of candidates) {
    const folded = foldedName(candidate);
    if (folded.length === 0) continue;
    const rank = needle === "" || folded.startsWith(needle) ? 0
      : folded.includes(` ${needle}`) ? 1 : -1;
    if (rank < 0) continue;
    const entry = { candidate, rank, folded };
    if (best.length === limit && (limit === 0 || compareRanked(entry, best[limit - 1]!) >= 0)) continue;
    let index = best.length;
    while (index > 0 && compareRanked(entry, best[index - 1]!) < 0) index -= 1;
    best.splice(index, 0, entry);
    if (best.length > limit) best.pop();
  }
  return best.map((entry) => entry.candidate);
}

interface RankedCandidate {
  candidate: MentionCandidate;
  rank: number;
  folded: string;
}

function compareRanked(left: RankedCandidate, right: RankedCandidate): number {
  if (left.rank !== right.rank) return left.rank - right.rank;
  const leftOnline = left.candidate.online === true ? 0 : 1;
  const rightOnline = right.candidate.online === true ? 0 : 1;
  if (leftOnline !== rightOnline) return leftOnline - rightOnline;
  if (left.folded !== right.folded) return left.folded < right.folded ? -1 : 1;
  return left.candidate.accountId < right.candidate.accountId ? -1 : 1;
}

// A candidate's folded name, once per candidate object rather than once per keystroke.
const foldedNames = new WeakMap<MentionCandidate, string>();

function foldedName(candidate: MentionCandidate): string {
  let folded = foldedNames.get(candidate);
  if (folded === undefined) {
    folded = fold(candidate.name);
    foldedNames.set(candidate, folded);
  }
  return folded;
}

/**
 * `value` with the token replaced by "@" and the name and a space, and where the caret goes (after
 * that space). A space that followed the token already is not written twice.
 */
export function applyMention(
  value: string,
  token: MentionToken,
  candidate: MentionCandidate,
): { value: string; caret: number } {
  const head = `${value.slice(0, token.start)}@${candidate.name} `;
  const tail = value.slice(token.end);
  return { value: head + (tail.startsWith(" ") ? tail.slice(1) : tail), caret: head.length };
}

/**
 * The members of a Space a message can mention: everyone but the reader, under the name the
 * timeline shows them by (a friend's name, else the name they signed for the Space), online as
 * presence says once it has answered. A member whose name this device does not hold is left out: a
 * mention finds its person by name, and an account id would mention no one.
 */
export function mentionCandidates(
  members: readonly ScopedSpaceMember[] | null,
  naming: ScopedAuthorNaming,
  presence: ScopedSpacePresence | null,
): MentionCandidate[] {
  if (members === null) return [];
  const online = new Map((presence?.members ?? []).map((row) => [row.accountId, row.online]));
  const seen = new Set<string>();
  const candidates: MentionCandidate[] = [];
  for (const member of members) {
    if (member.isLocal || member.accountId === naming.localAccountId || seen.has(member.accountId)) continue;
    const author = scopedAuthor(member.accountId, naming);
    if (author.kind === "id" || author.name.trim().length === 0) continue;
    seen.add(member.accountId);
    candidates.push({
      accountId: member.accountId,
      name: author.name.trim(),
      online: presence === null ? null : (online.get(member.accountId) ?? false),
      bot: member.automated,
      ...(member.automated && member.aiOperated === true ? { ai: true } : {}),
    });
  }
  return candidates;
}
