// #channel suggestions (#220): typing "#" and letters offers the text channels of this Space the
// reader can see; picking one writes "#" and its current name, which is all a channel mention is
// (message text is plain, `channelMention.ts` finds the visible channel again by that name).

import { fold } from "../../app/notifications/mentions";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";

/** The longest query looked for after a "#". */
export const CHANNEL_QUERY_MAX = 60;
/** How many channel suggestions the list shows. */
export const CHANNEL_LIST_MAX = 8;

/** A text channel that can be mentioned. */
export interface ChannelCandidate {
  channelId: string;
  /** What a mention writes after the "#": the channel's current name. */
  name: string;
}

/** The "#" being typed: `[start, end)` holds it and what follows it, `query` the letters after. */
export interface ChannelToken {
  start: number;
  end: number;
  query: string;
}

const WORD_CHARACTER = /[\p{L}\p{N}_-]/u;
/** A "#" after these is inside an address or path ("https://x/#general"), not a mention. */
const NOT_BEFORE = /[\p{L}\p{N}_./:-]$/u;

/**
 * The channel being typed at `caret`, or null. A "#" opens one when nothing that belongs to a word
 * stands before it, and the letters after it hold no line break and start with no space. A channel
 * name may have a space, so the query goes on across spaces.
 */
export function findChannelToken(value: string, caret: number): ChannelToken | null {
  if (caret < 1 || caret > value.length) return null;
  const from = Math.max(0, caret - CHANNEL_QUERY_MAX - 1);
  const hash = value.slice(from, caret).lastIndexOf("#");
  if (hash < 0) return null;
  const start = from + hash;
  const query = value.slice(start + 1, caret);
  if (query.length > CHANNEL_QUERY_MAX || /[\n\r]/u.test(query) || /^\s/u.test(query)) return null;
  if (start > 0 && NOT_BEFORE.test(value.slice(0, start))) return null;
  let end = caret;
  while (end < value.length && WORD_CHARACTER.test(value[end] ?? "")) end += 1;
  return { start, end, query };
}

/**
 * The channels `query` points at, at most `limit`, best first: those whose name begins with it,
 * then those with a later word that does; then by name. An empty query lists everyone.
 */
export function channelMatches(
  candidates: readonly ChannelCandidate[],
  query: string,
  limit: number = CHANNEL_LIST_MAX,
): ChannelCandidate[] {
  const needle = fold(query);
  const best: { candidate: ChannelCandidate; rank: number; folded: string }[] = [];
  for (const candidate of candidates) {
    const folded = fold(candidate.name);
    if (folded.length === 0) continue;
    const rank = needle === "" || folded.startsWith(needle) ? 0 : folded.includes(needle) ? 1 : -1;
    if (rank < 0) continue;
    const entry = { candidate, rank, folded };
    if (best.length === limit && (limit === 0 || compare(entry, best[limit - 1]!) >= 0)) continue;
    let index = best.length;
    while (index > 0 && compare(entry, best[index - 1]!) < 0) index -= 1;
    best.splice(index, 0, entry);
    if (best.length > limit) best.pop();
  }
  return best.map((entry) => entry.candidate);
}

function compare(
  left: { candidate: ChannelCandidate; rank: number; folded: string },
  right: { candidate: ChannelCandidate; rank: number; folded: string },
): number {
  if (left.rank !== right.rank) return left.rank - right.rank;
  if (left.folded !== right.folded) return left.folded < right.folded ? -1 : 1;
  return left.candidate.channelId < right.candidate.channelId ? -1 : 1;
}

/** `value` with the token replaced by "#" and the name and a space, and where the caret goes. */
export function applyChannel(
  value: string,
  token: ChannelToken,
  candidate: ChannelCandidate,
): { value: string; caret: number } {
  const head = `${value.slice(0, token.start)}#${candidate.name} `;
  const tail = value.slice(token.end);
  return { value: head + (tail.startsWith(" ") ? tail.slice(1) : tail), caret: head.length };
}

/** The text channels of a Space the reader can see, by their current names. */
export function channelCandidates(
  channels: readonly Pick<ScopedChannelSummary, "channelId" | "name" | "channelType">[],
): ChannelCandidate[] {
  return channels
    .filter((channel) => channel.channelType === "text")
    .map((channel) => ({ channelId: channel.channelId, name: channel.name }));
}
