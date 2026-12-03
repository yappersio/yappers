import type {
  GroupInfo, GroupCall, GroupInvitation, CreatedGroup, GroupApproval,
} from "./groupsBridge";
import {
  array, assertBoolean, assertClosedValue, assertOptionalScopedId,
  assertOptionalString, assertSafeCount, assertScopedId, exactKeys, record,
  parseScopedOperationResponse, parseScopedOperationsResponse, U32_MAX,
} from "./scopedValidation";
import { BridgeValidationError } from "./commandErrors";

const flags = ["unreadPartial", "ongoingCall", "isOwner", "isAdmin", "canInvite", "canEditInfo",
  "canStream", "everyoneInvites", "everyoneEdits", "requiresApproval", "syncing", "archived",
  "keysNeedUpdate", "locked"];
const fields = ["groupId", "name", "description", "textChannelId", "voiceChannelId", "memberCount", "previewMembers",
  "avatarOperationId", "lastActivityMs", "previewOperationId", "unreadCount", "revision", "history",
  ...flags];
export function parseGroupInfo(value: unknown): GroupInfo {
  const row=record(value,"Group"); exactKeys(row,fields,"Group");
  for(const key of ["groupId","textChannelId","voiceChannelId"])assertScopedId(row[key],`Group ${key}`);
  if(row.textChannelId===row.voiceChannelId)throw new BridgeValidationError("Group slots collide");
  // An unnamed group's name is empty; the reader shows its members' names.
  if(typeof row.name!=="string" || row.name.trim()!==row.name)throw new BridgeValidationError("Group name"); assertOptionalString(row.description,"Group description");
  if(new TextEncoder().encode(row.name).length>128 || (row.description!==null && new TextEncoder().encode(row.description).length>1024))throw new BridgeValidationError("Group info exceeds its bounds");
  assertOptionalScopedId(row.avatarOperationId,"Group avatar"); assertOptionalScopedId(row.previewOperationId,"Group preview");
  assertSafeCount(row.memberCount,"Group members",U32_MAX);
  const preview=array(row.previewMembers,"Group preview members");
  if(preview.length>3)throw new BridgeValidationError("Group preview members exceed three");
  for(const value of preview){const member=record(value,"Group preview member"); exactKeys(member,["accountId","displayName"],"Group preview member");
    assertScopedId(member.accountId,"Group preview member id"); assertOptionalString(member.displayName,"Group preview member name");}
  if(new Set(preview.map(m=>(m as {accountId:string}).accountId)).size!==preview.length)throw new BridgeValidationError("Duplicate group preview member"); assertSafeCount(row.lastActivityMs,"Group activity"); assertSafeCount(row.revision,"Group revision");
  if(row.unreadCount!==null)assertSafeCount(row.unreadCount,"Group unread",U32_MAX);
  for (const key of flags) assertBoolean(row[key], `Group ${key}`);
  assertClosedValue(row.history,["full","from_join"],"Group history");
  return row as unknown as GroupInfo;
}
export function parseGroups(value: unknown): GroupInfo[] {
  const groups=array(value,"Groups").map(parseGroupInfo);
  if(new Set(groups.map(group=>group.groupId)).size!==groups.length)throw new BridgeValidationError("Duplicate group");
  return groups;
}
export function parseGroupCall(value: unknown): GroupCall {
  const row = record(value, "Group call");
  exactKeys(row, ["groupId", "voiceChannelId", "participants", "ringing", "ringUntilMs",
    "localJoined", "video"], "Group call");
  assertScopedId(row.groupId,"Group call id");assertScopedId(row.voiceChannelId,"Group call channel");
  const people=array(row.participants,"Group call participants");for(const id of people)assertScopedId(id,"Group call participant");
  if(new Set(people).size!==people.length)throw new BridgeValidationError("Duplicate call participant");
  assertBoolean(row.video,"Group video");
  assertBoolean(row.ringing,"Group ringing");assertBoolean(row.localJoined,"Group joined");if(row.ringUntilMs!==null)assertSafeCount(row.ringUntilMs,"Group ring deadline");
  return row as unknown as GroupCall;
}

export function parseGroupInvitation(value: unknown): GroupInvitation {
  const row = record(value, "Group invitation");
  exactKeys(row, ["accountId", "operationId", "pendingApproval", "linkText", "failed"],
    "Group invitation");
  assertScopedId(row.accountId, "Invitation account");
  assertOptionalScopedId(row.operationId, "Invitation operation");
  assertOptionalString(row.linkText, "Invitation link");
  assertBoolean(row.pendingApproval, "Invitation pending");
  assertBoolean(row.failed, "Invitation failed");
  return row as unknown as GroupInvitation;
}

export function parseCreatedGroup(value: unknown): CreatedGroup {
  const row = record(value, "Created group");
  exactKeys(row, ["genesisOperationId", "group", "invitations"], "Created group");
  assertScopedId(row.genesisOperationId, "Group genesis");
  return { genesisOperationId: row.genesisOperationId, group: parseGroupInfo(row.group),
    invitations: array(row.invitations, "Group invitations").map(parseGroupInvitation) };
}

export function parseGroupAction(value: unknown):
  | { kind: "one"; result: { operationId: string } }
  | { kind: "many"; result: { operationIds: string[] } } {
  const row = record(value, "Group action");
  exactKeys(row, ["kind", "result"], "Group action");
  assertClosedValue(row.kind, ["one", "many"], "Group action kind");
  if (row.kind === "one") return { kind: "one", result: parseScopedOperationResponse(row.result) };
  return { kind: "many", result: parseScopedOperationsResponse(row.result) };
}

export function parseGroupApprovals(value: unknown): GroupApproval[] {
  return array(value, "Group approvals").map((value) => {
    const row = record(value, "Group approval");
    exactKeys(row, ["operationId", "issuer", "target", "requestedAtMs", "kind"], "Group approval");
    assertScopedId(row.operationId, "Approval operation");
    assertScopedId(row.issuer, "Approval issuer");
    assertOptionalScopedId(row.target, "Approval target");
    assertSafeCount(row.requestedAtMs, "Approval time");
    assertClosedValue(row.kind, ["invite", "link", "join"], "Approval kind");
    return row as unknown as GroupApproval;
  });
}

export function parseApprovedGroupRequest(value: unknown): {
  operationId: string; linkText: string | null;
} {
  const row = record(value, "Approved group request");
  exactKeys(row, ["operationId", "linkText"], "Approved group request");
  assertScopedId(row.operationId, "Approval operation");
  assertOptionalString(row.linkText, "Approval link");
  return { operationId: row.operationId, linkText: row.linkText };
}

export function parseCreatedGroupLink(value: unknown): {
  linkOperationId: string; linkText: string | null; pendingApproval: boolean;
} {
  const row = record(value, "Created group link");
  exactKeys(row, ["linkOperationId", "linkText", "pendingApproval"], "Created group link");
  assertScopedId(row.linkOperationId, "Link operation");
  assertOptionalString(row.linkText, "Group link");
  assertBoolean(row.pendingApproval, "Link pending approval");
  return { linkOperationId: row.linkOperationId, linkText: row.linkText,
    pendingApproval: row.pendingApproval };
}
