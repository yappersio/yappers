import { useGroups } from "./groupData";
import { useGroupLabel } from "./groupMembers";

/** A group's call runs in a room of its own, whose names are internal. */
export interface GroupCallPlace {
  label: string;
  /** The group's conversation, where its call shows. */
  target: string;
}

/** The group `roomId` belongs to, as its call names and opens it; `null` for a Space. */
export function useGroupCallPlace(accountId: string, roomId: string | null): GroupCallPlace | null {
  const { groups } = useGroups(accountId);
  const label = useGroupLabel();
  const group = groups.find((candidate) => candidate.groupId === roomId);
  return group === undefined
    ? null
    : { label: label(group), target: `/messages/groups/${group.groupId}` };
}
