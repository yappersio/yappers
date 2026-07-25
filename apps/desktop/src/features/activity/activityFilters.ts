import type { ActivityItemSnapshot } from "../../bridge/backend";

export type ActivityDirectionFilter = "all" | ActivityItemSnapshot["direction"];
export type ActivityKindFilter = "all" | "delivery" | "friend-control";
export type ActivityStateFilter = "all" | ActivityItemSnapshot["state"];

export interface ActivityFilters {
  direction: ActivityDirectionFilter;
  kind: ActivityKindFilter;
  state: ActivityStateFilter;
  needsAttention: boolean;
}

export const initialActivityFilters: ActivityFilters = {
  direction: "all",
  kind: "all",
  state: "all",
  needsAttention: false,
};

export function filterLoadedActivity(
  items: readonly ActivityItemSnapshot[],
  filters: ActivityFilters,
): ActivityItemSnapshot[] {
  return items.filter((item) => {
    if (filters.direction !== "all" && item.direction !== filters.direction) {
      return false;
    }
    if (
      filters.kind === "delivery" &&
      item.packetKind !== "generic"
    ) {
      return false;
    }
    if (
      filters.kind === "friend-control" &&
      item.packetKind === "generic"
    ) {
      return false;
    }
    if (filters.state !== "all" && item.state !== filters.state) {
      return false;
    }
    if (
      filters.needsAttention &&
      !activityNeedsAttention(item)
    ) {
      return false;
    }
    return true;
  });
}

export function activityNeedsAttention(item: ActivityItemSnapshot): boolean {
  return (
    item.state === "pending" ||
    item.state === "retrying" ||
    item.state === "failed" ||
    item.state === "unavailable"
  );
}
