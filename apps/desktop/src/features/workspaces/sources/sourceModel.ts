import type { ContactSnapshot } from "../../../bridge/backend";
import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../../bridge/scopedSpacesBridge";
import type { GroupInfo } from "../../../bridge/groupsBridge";
import type { ConversationSource, WorkspaceSource } from "../model/types";

export function underlyingSource(source: WorkspaceSource): Exclude<WorkspaceSource, { kind: "pins" | "files" }> {
  return source.kind === "pins" || source.kind === "files" ? source.source : source;
}
export function scopedSourceIds(source: WorkspaceSource): { spaceId: string; channelId: string } | null {
  const target = underlyingSource(source);
  if (target.kind === "dm") return null;
  return { spaceId: target.kind === "group" ? target.groupId : target.spaceId, channelId: target.channelId };
}
export function conversationSource(source: WorkspaceSource): ConversationSource | null {
  const target = underlyingSource(source);
  return target.kind === "dm" || target.kind === "group" || target.kind === "channel" ? target : null;
}
export type SourceAvailability = "ready" | "loading" | "blocked" | "unavailable";
/** Unknown/loading membership is distinct from authoritative revocation. */
export function sourceAvailability(source: WorkspaceSource, context: {
  contacts: readonly Pick<ContactSnapshot, "accountId" | "state">[];
  spaces?: readonly Pick<ScopedSpaceSummary, "spaceId" | "isMember" | "isOwner" | "archived">[];
  groups?: readonly Pick<GroupInfo, "groupId" | "archived" | "syncing">[];
  channels?: readonly Pick<ScopedChannelSummary, "channelId">[];
}): SourceAvailability {
  const target = underlyingSource(source);
  if (target.kind === "dm") {
    const peer = context.contacts.find(row => row.accountId === target.peerId);
    return peer?.state === "accepted" ? "ready" : peer?.state === "blocked" ? "blocked" : "unavailable";
  }
  if (target.kind === "group") {
    if (context.groups === undefined) return "loading";
    const group = context.groups.find(row => row.groupId === target.groupId);
    if (group === undefined || group.archived) return "unavailable";
    if (group.syncing) return "loading";
  } else {
    if (context.spaces === undefined) return "loading";
    const space = context.spaces.find(row => row.spaceId === target.spaceId);
    if (space === undefined || space.archived || (!space.isMember && !space.isOwner)) return "unavailable";
  }
  if (context.channels === undefined) return "loading";
  return context.channels.some(row => row.channelId === target.channelId) ? "ready" : "unavailable";
}
