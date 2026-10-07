import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { joinScopedDashboardSpaces, sortScopedDashboardSpaces } from "../../features/scopedSpaces/scopedSpacesDashboardModel";
import { rankCommandResults } from "./rank";
import type { CommandGroup, CommandRecent, CommandResult } from "./types";

const SUGGESTED_GROUPS: ReadonlySet<CommandGroup> = new Set(["actions", "places", "appearance"]);
const MAX_SPACE_SUGGESTIONS = 5;
const MAX_EMPTY_RESULTS = 30;
/** Recents are a presentation group, never a provider or persisted destination kind. */
export type CommandDisplayGroup = CommandGroup | "recents";

/** The dashboard's exact Latest activity order, with no invented activity for missing facts. */
export function commandSpaceSuggestionOrder(
  spaces: readonly ScopedSpaceSummary[],
  dashboards: readonly ScopedSpaceDashboard[],
  dockSpaceIds: readonly string[],
  localeTag: string,
): string[] {
  const eligible = spaces.filter((space) => space.isMember && !space.archived);
  return sortScopedDashboardSpaces(joinScopedDashboardSpaces(eligible, dashboards), "activity", dockSpaceIds, localeTag)
    .map((space) => space.spaceId);
}

/** Dashboard top-five suggestions precede recents; each current destination appears only once. */
export function emptyCommandGroups(
  registry: readonly CommandResult[],
  orderedSpaceIds: readonly string[],
  recents: readonly CommandRecent[],
): [CommandDisplayGroup, CommandResult[]][] {
  const unique: CommandResult[] = [];
  const registryIds = new Set<string>();
  for (const result of registry) {
    if (registryIds.has(result.id)) continue;
    registryIds.add(result.id);
    unique.push(result);
  }
  const recentIds = new Set(recents.map((recent) => recent.destinationId));
  const eligibleSpaceIds = new Set(orderedSpaceIds);
  const spaceResults = new Map(unique.flatMap((result) =>
    result.safeRecentDestination && result.group === "spaces" && result.intent.kind === "open-space"
      ? [[result.intent.spaceId, result] as const] : []));
  const suggestions: CommandResult[] = [];
  const suggestedIds = new Set<string>();
  for (const spaceId of orderedSpaceIds.slice(0, MAX_SPACE_SUGGESTIONS)) {
    const result = spaceResults.get(spaceId);
    if (result === undefined || recentIds.has(result.id) || suggestedIds.has(result.id)) continue;
    suggestions.push(result);
    suggestedIds.add(result.id);
    if (suggestions.length === MAX_SPACE_SUGGESTIONS) break;
  }
  const emptyEligible = unique.filter((result) =>
    result.intent.kind !== "open-channel" && result.intent.kind !== "join-voice" &&
    (result.intent.kind !== "open-space" || eligibleSpaceIds.has(result.intent.spaceId)));
  const recentRows = rankCommandResults(emptyEligible.filter((result) =>
    result.safeRecentDestination && recentIds.has(result.id)), "", recents,
    MAX_EMPTY_RESULTS - suggestions.length);
  const pool = emptyEligible.filter((result) =>
    !suggestedIds.has(result.id) && !recentIds.has(result.id) && SUGGESTED_GROUPS.has(result.group));
  const ranked = rankCommandResults(pool, "", recents, MAX_EMPTY_RESULTS - suggestions.length - recentRows.length);
  const byGroup = new Map<CommandDisplayGroup, CommandResult[]>();
  if (suggestions.length > 0) byGroup.set("spaces", suggestions);
  if (recentRows.length > 0) byGroup.set("recents", recentRows);
  for (const result of ranked) {
    const members = byGroup.get(result.group);
    if (members === undefined) byGroup.set(result.group, [result]);
    else members.push(result);
  }
  return [...byGroup.entries()];
}
