import type { GroupInfo } from "../../bridge/groupsBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { GroupPhoto } from "./GroupPhoto";
import { groupStack, useLoadedGroupMembers } from "./groupMembers";

/**
 * A group's avatar in a chat row (0.0.1 test #114), in the same box as a person's: the group's own
 * photo, else up to three of the members this device already holds, overlapping, the last slot an
 * empty frame with "+N" when more people are in it, else the group's initial.
 */
export function GroupAvatar({ accountId, info, name, nameOf, size }: {
  accountId: string; info: GroupInfo; name: string; nameOf: (member: ScopedSpaceMember) => string | null; size: "lg" | "xl";
}) {
  const members = useLoadedGroupMembers(accountId, info.groupId);
  if (info.avatarOperationId !== null) return <GroupPhoto info={info} size={size} />;
  if (members.length === 0) return <HubAvatar name={name} size={size} standalone={false} />;
  const stack = groupStack(members, info.memberCount, member => nameOf(member) !== null);
  const slots = stack.members.length + (stack.more > 0 ? 1 : 0);
  return <span className="group-avatar-stack" data-size={size} data-slots={slots} aria-hidden="true">
    {stack.members.map(member => <HubAvatar key={member.accountId} seed={member.accountId}
      name={nameOf(member) ?? undefined} size={size === "lg" ? "sm" : "md"} standalone={false} />)}
    {stack.more > 0 && <span className="group-avatar-more" data-type="badge">+{stack.more}</span>}
  </span>;
}
