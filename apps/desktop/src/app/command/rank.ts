import type { CommandRecent, CommandResult } from "./types";

const MAX_QUERY_LENGTH = 160;
const MAX_RANKED_RESULTS = 30;

/** A result's searchable text, normalised once per result (not per keystroke). */
interface SearchKeys {
  title: string;
  fields: readonly string[];
  words: readonly string[];
  /** The tie-break order: group, then id. */
  order: string;
}

const keysOf = new WeakMap<CommandResult, SearchKeys>();

function searchKeys(result: CommandResult): SearchKeys {
  let keys = keysOf.get(result);
  if (keys === undefined) {
    const title = normalize(result.title);
    const fields = [title, normalize(result.subtitle ?? ""), ...result.keywords.map(normalize)];
    keys = {
      title,
      fields,
      words: fields.flatMap((field) => field.split(/[\s._:/@-]+/u)).filter((word) => word.length > 0),
      order: `${result.group} ${result.id}`,
    };
    keysOf.set(result, keys);
  }
  return keys;
}

/**
 * Normalises a registry's search keys up front (when the palette opens), so
 * a keystroke only compares precomputed strings.
 */
export function prepareCommandResults<T extends readonly CommandResult[]>(results: T): T {
  for (const result of results) searchKeys(result);
  return results;
}

export function rankCommandResults(
  results: readonly CommandResult[],
  query: string,
  recents: readonly CommandRecent[],
  limit = MAX_RANKED_RESULTS,
): CommandResult[] {
  const normalizedQuery = normalize(query).slice(0, MAX_QUERY_LENGTH);
  const recentRank = new Map(recents.map((recent, index) => [recent.destinationId, index]));
  const scored: { result: CommandResult; score: number; order: string }[] = [];
  for (const result of results) {
    const keys = searchKeys(result);
    const score = scoreResult(result, keys, normalizedQuery, recentRank);
    if (score !== null) scored.push({ result, score, order: keys.order });
  }
  scored.sort(
    (left, right) => right.score - left.score || (left.order < right.order ? -1 : left.order > right.order ? 1 : 0),
  );
  return scored.slice(0, Math.max(0, Math.min(limit, MAX_RANKED_RESULTS))).map(({ result }) => result);
}

function scoreResult(
  result: CommandResult,
  keys: SearchKeys,
  query: string,
  recentRank: ReadonlyMap<string, number>,
): number | null {
  const recent = recentRank.get(result.id);
  if (query.length === 0) {
    return recent === undefined ? 10 : 60 - Math.min(recent, 20);
  }
  if (keys.title === query) return 120;
  if (keys.title.startsWith(query)) return 100 + recentBoost(recent);
  if (keys.words.some((word) => word.startsWith(query))) return 70 + recentBoost(recent);
  if (keys.fields.some((field) => field.includes(query))) return 40 + recentBoost(recent);
  return null;
}

function recentBoost(index: number | undefined): number {
  return index === undefined ? 0 : Math.max(1, 10 - index);
}

function normalize(value: string): string {
  return value.normalize("NFKC").trim().toLocaleLowerCase("en");
}
