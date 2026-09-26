import type { CommandResult } from "../types";

/**
 * A provider's results in a stable order. Providers return every result
 * they know (all in memory); the palette limits after ranking, so no cap
 * decides what a query can find.
 */
export function stableById(results: CommandResult[]): CommandResult[] {
  return results.sort((left, right) => left.id.localeCompare(right.id));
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
