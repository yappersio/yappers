import type { GroupInfo } from "../../bridge/groupsBridge";
/** Both catch-up and live delivery obey the same group-chat exclusions. */
export function groupNotificationsSilent(
  group: Pick<GroupInfo, "groupId" | "archived" | "syncing"> | null | undefined,
  muted: readonly string[],
): boolean {
  return !!group && (group.archived || group.syncing || muted.includes(`group:${group.groupId}`));
}
