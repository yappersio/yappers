import type { AppInvalidatedEvent } from "../../bridge/stateEvents";

/**
 * What one event asks the group owner to read again: everything (the groups, their previews and
 * calls, and the Spaces' summary), only the Spaces' summary (a Space that is not a group changed:
 * its unread counts feed the Chats badge), or nothing.
 */
export type GroupReload = "all" | "spaces" | null;

export function groupReloadFor(
  event: Pick<AppInvalidatedEvent, "full" | "scopes">,
  groups: readonly { groupId: string }[],
): GroupReload {
  if (event.full) return "all";
  const isGroup = (spaceId: string) => groups.some((group) => group.groupId === spaceId);
  let spaces = false;
  for (const scope of event.scopes) {
    switch (scope.kind) {
      case "account":
      case "spaceList":
        return "all";
      case "space":
      case "spaceChannel":
        if (isGroup(scope.spaceId)) return "all";
        spaces = true;
        break;
      case "spacePresence":
      case "spaceMemberProfiles":
        if (isGroup(scope.spaceId)) return "all";
        break;
      default:
        break;
    }
  }
  return spaces ? "spaces" : null;
}

/** Two reloads asked while one runs: the wider one follows it. */
export function mergeGroupReload(held: GroupReload, next: GroupReload): GroupReload {
  return held === "all" || next === "all" ? "all" : held ?? next;
}
