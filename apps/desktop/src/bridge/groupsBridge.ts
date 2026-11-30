import { parseScopedOperationResponse } from "./scopedValidation";
import {
  parseGroupInfo, parseGroups, parseGroupCall, parseGroupInvitation, parseCreatedGroup,
  parseGroupAction, parseGroupApprovals,
  parseApprovedGroupRequest, parseCreatedGroupLink,
} from "./groupDto";
import type { InvalidationScope } from "./stateEvents";
import { invoke } from "@tauri-apps/api/core";
import {
  scopedJoinLinks, scopedRevokeJoinLink, scopedJoinLinkText,
  scopedApproveJoinRequest, scopedDenyJoinRequest,
} from "./scopedJoinBridge";
import { parseScopedVoiceState, type ScopedVoiceState } from "./scopedVoiceBridge";

export interface GroupInfo {
  groupId: string;
  name: string;
  description: string | null;
  textChannelId: string;
  voiceChannelId: string;
  memberCount: number;
  /** Up to three other members, never this account, in a stable order: a list row's stack and name before the page loads the members. */
  previewMembers: GroupPreviewMember[];
  avatarOperationId: string | null;
  lastActivityMs: number;
  previewOperationId: string | null;
  unreadCount: number | null;
  unreadPartial: boolean;
  ongoingCall: boolean;
  revision: number;
  isOwner: boolean;
  isAdmin: boolean;
  canInvite: boolean;
  canEditInfo: boolean;
  /** This account may send a camera or screen in the group's call. */
  canStream: boolean;
  everyoneInvites: boolean;
  everyoneEdits: boolean;
  requiresApproval: boolean;
  history: "full" | "from_join";
  syncing: boolean;
  archived: boolean;
  /** The group holds governance this build cannot apply: key rotations and access grants wait for an update. */
  keysNeedUpdate: boolean;
  /** #173: the group is locked and the Locked chats session is closed. */
  locked: boolean;
}
/** A member a group's list row shows before its page loads; `displayName` is the profile name this device holds, if any. */
export interface GroupPreviewMember { accountId: string; displayName: string | null }
export interface GroupInvitation { accountId: string; operationId: string | null; pendingApproval: boolean; linkText: string | null; failed: boolean }
export interface CreatedGroup { genesisOperationId: string; group: GroupInfo; invitations: GroupInvitation[] }
export interface GroupCall {
  video: boolean; groupId: string; voiceChannelId: string; participants: string[];
  ringing: boolean; ringUntilMs: number | null; localJoined: boolean;
}
export type GroupAdminAction = "leave" | "kick" | "ban" | "appoint_admin" | "remove_admin" | "transfer" | "delete";

export const listGroups = async (): Promise<GroupInfo[]> => parseGroups(await invoke("scoped_list_groups"));
export const groupInfo = async (groupId: string): Promise<GroupInfo> => { const group=parseGroupInfo(await invoke("scoped_group_info", { groupId })); if(group.groupId!==groupId)throw new Error("Group target changed"); return group; };
export const createGroup = (name: string, members: readonly string[]): Promise<CreatedGroup> =>
  invoke<unknown>("scoped_create_group", { name, members }).then(parseCreatedGroup);
export const updateGroupInfo = (
  groupId: string, name: string | null, description: string | null,
): Promise<{ operationId: string }> =>
  invoke<unknown>("scoped_update_group_info", { groupId, name, description })
    .then(parseScopedOperationResponse);
export const inviteToGroup = (groupId: string, accountId: string): Promise<GroupInvitation> =>
  invoke<unknown>("scoped_group_invite", { groupId, accountId }).then(parseGroupInvitation);
export const groupAction = (
  groupId: string, action: GroupAdminAction, accountId: string | null = null,
): Promise<
  | { kind: "one"; result: { operationId: string } }
  | { kind: "many"; result: { operationIds: string[] } }
> => invoke<unknown>("scoped_group_action", { groupId, action, accountId }).then(parseGroupAction);
export const setGroupSettings = (groupId: string, everyoneInvites: boolean, everyoneEdits: boolean, approval: boolean, fullHistory: boolean): Promise<void> => invoke("scoped_group_settings", { groupId, everyoneInvites, everyoneEdits, approval, fullHistory });
export const groupCall = async (groupId: string): Promise<GroupCall> => {const call=parseGroupCall(await invoke("scoped_group_call", { groupId }));if(call.groupId!==groupId)throw new Error("Group call target changed");return call;};
export const joinGroupCall = (groupId: string): Promise<ScopedVoiceState> =>
  invoke("scoped_join_group_call", { groupId }).then(parseScopedVoiceState);
export const declineGroupCall = (groupId: string): Promise<void> => invoke("scoped_decline_group_call", { groupId });
export const setGroupCallAttention = (groupId: string, muted: boolean, dnd: boolean): Promise<void> => invoke("scoped_group_call_attention", { groupId, muted, dnd });

export interface GroupApproval { operationId: string; issuer: string; target: string | null; requestedAtMs: number; kind: "invite" | "link" | "join" }
export const groupApprovals = (groupId: string): Promise<GroupApproval[]> =>
  invoke<unknown>("scoped_group_approvals", { groupId }).then(parseGroupApprovals);
export const approveGroupRequest = (
  groupId: string, operationId: string, kind: Exclude<GroupApproval["kind"], "join">,
): Promise<{ operationId: string; linkText: string | null }> =>
  invoke<unknown>("scoped_approve_group_request", { groupId, operationId, kind })
    .then(parseApprovedGroupRequest);
export const createGroupLink = (
  groupId: string, expiresInMs: number | null, maxUses: number | null, requiresApproval: boolean,
): Promise<{ linkOperationId: string; linkText: string | null; pendingApproval: boolean }> =>
  invoke<unknown>("scoped_create_group_link", { groupId, expiresInMs, maxUses, requiresApproval })
    .then(parseCreatedGroupLink);

export const denyGroupRequest = (
  groupId: string, operationId: string,
): Promise<{ operationId: string }> =>
  invoke<unknown>("scoped_deny_group_request", { groupId, operationId })
    .then(parseScopedOperationResponse);
export const groupLinks = scopedJoinLinks;
export const revokeGroupLink = scopedRevokeJoinLink;
export const groupLinkText = scopedJoinLinkText;
export const approveGroupJoin = scopedApproveJoinRequest;
export const denyGroupJoin = scopedDenyJoinRequest;

/** Scoped rooms retain one bounded event stream for both signed kinds. */
export function invalidatesGroups(scopes: readonly InvalidationScope[], groupId?: string): boolean {
  return scopes.some(scope => scope.kind === "account" || scope.kind === "spaceList"
    || ((scope.kind === "space" || scope.kind === "spaceChannel" || scope.kind === "spacePresence"
      || scope.kind === "spaceMemberProfiles")
      && (groupId === undefined || scope.spaceId === groupId)));
}
