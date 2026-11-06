import type { GroupInfo } from "../../bridge/groupsBridge";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { GroupPhoto } from "./GroupPhoto";
import { groupStack, type MemberNamer, type StackSlot } from "./groupMembers";

/**
 * A group's avatar in a chat row (0.0.1 test #114), in the same box as a person's: the group's own
 * photo, else up to three of its members from the group info (no member list read), overlapping,
 * the last slot an empty frame with "+N" when more people are in it, else the group's initial.
 */
export function GroupAvatar({ info, name, local, nameOf, size }: {
  info: GroupInfo; name: string; local: StackSlot; nameOf: MemberNamer; size: "lg" | "xl";
}) {
  if (info.avatarOperationId !== null) return <GroupPhoto info={info} size={size} />;
  if (info.previewMembers.length === 0) return <HubAvatar name={name} size={size} standalone={false} />;
  const stack = groupStack(info.previewMembers, info.memberCount, local, nameOf);
  const slots = stack.members.length + (stack.more > 0 ? 1 : 0);
  return <span className="group-avatar-stack" data-size={size} data-slots={slots} aria-hidden="true">
    {stack.members.map(member => <HubAvatar key={member.accountId} seed={member.accountId}
      name={member.name ?? undefined} size={size === "lg" ? "sm" : "md"} standalone={false} />)}
    {stack.more > 0 && <span className="group-avatar-more" data-type="badge">+{stack.more}</span>}
  </span>;
}
