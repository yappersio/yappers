import type { CommandResult } from "../types";

export function boundedStable(
  results: CommandResult[],
  limit: number,
): CommandResult[] {
  return results
    .sort((left, right) => left.id.localeCompare(right.id))
    .slice(0, limit);
}

export function textParts(
  source: readonly [string, string, ...string[]],
): {
  title: string;
  subtitle: string;
  keywords: readonly string[];
} {
  return {
    title: source[0],
    subtitle: source[1],
    keywords: source.slice(2),
  };
}
