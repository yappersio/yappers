import type { CommandRecent, CommandResult } from "./types";

const MAX_QUERY_LENGTH = 160;
const MAX_RANKED_RESULTS = 30;

export function rankCommandResults(
  results: readonly CommandResult[],
  query: string,
  recents: readonly CommandRecent[],
  limit = MAX_RANKED_RESULTS,
): CommandResult[] {
  const normalizedQuery = normalize(query).slice(0, MAX_QUERY_LENGTH);
  const recentRank = new Map(
    recents.map((recent, index) => [recent.destinationId, index]),
  );
  return results
    .map((result) => ({
      result,
      score: scoreResult(result, normalizedQuery, recentRank),
    }))
    .filter((candidate) => candidate.score !== null)
    .sort(
      (left, right) =>
        (right.score ?? 0) - (left.score ?? 0) ||
        left.result.group.localeCompare(right.result.group) ||
        left.result.id.localeCompare(right.result.id),
    )
    .slice(0, Math.max(0, Math.min(limit, MAX_RANKED_RESULTS)))
    .map(({ result }) => result);
}

function scoreResult(
  result: CommandResult,
  query: string,
  recentRank: ReadonlyMap<string, number>,
): number | null {
  const recent = recentRank.get(result.id);
  if (query.length === 0) {
    return recent === undefined ? 10 : 60 - Math.min(recent, 20);
  }
  const title = normalize(result.title);
  const fields = [
    title,
    normalize(result.subtitle ?? ""),
    ...result.keywords.map(normalize),
  ];
  if (title === query) return 120;
  if (title.startsWith(query)) return 100 + recentBoost(recent);
  if (fields.some((field) => wordBoundary(field, query))) {
    return 70 + recentBoost(recent);
  }
  if (fields.some((field) => field.includes(query))) {
    return 40 + recentBoost(recent);
  }
  return null;
}

function recentBoost(index: number | undefined): number {
  return index === undefined ? 0 : Math.max(1, 10 - index);
}

function normalize(value: string): string {
  return value.normalize("NFKC").trim().toLocaleLowerCase("en");
}

function wordBoundary(value: string, query: string): boolean {
  return value
    .split(/[\s._:/@-]+/u)
    .some((part) => part.startsWith(query));
}
