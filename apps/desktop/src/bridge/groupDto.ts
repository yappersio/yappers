import type { GroupInfo, GroupCall } from "./groupsBridge";
import { array, assertBoolean, assertClosedValue, assertNonEmptyString, assertOptionalScopedId, assertOptionalString, assertSafeCount, assertScopedId, exactKeys, record, U32_MAX } from "./scopedValidation";
import { BridgeValidationError } from "./commandErrors";

const fields = ["groupId", "name", "description", "textChannelId", "voiceChannelId", "memberCount", "avatarOperationId", "lastActivityMs", "previewOperationId", "unreadCount", "unreadPartial", "ongoingCall", "revision", "isOwner", "isAdmin", "canInvite", "canEditInfo", "everyoneInvites", "everyoneEdits", "requiresApproval", "history", "syncing", "archived", "updateRequired"];
export function parseGroupInfo(value: unknown): GroupInfo {
  const row=record(value,"Group"); exactKeys(row,fields,"Group");
  for(const key of ["groupId","textChannelId","voiceChannelId"])assertScopedId(row[key],`Group ${key}`);
  if(row.textChannelId===row.voiceChannelId)throw new BridgeValidationError("Group slots collide");
  assertNonEmptyString(row.name,"Group name"); assertOptionalString(row.description,"Group description");
  if(new TextEncoder().encode(row.name).length>128 || (row.description!==null && new TextEncoder().encode(row.description).length>1024))throw new BridgeValidationError("Group info exceeds its bounds");
  assertOptionalScopedId(row.avatarOperationId,"Group avatar"); assertOptionalScopedId(row.previewOperationId,"Group preview");
  assertSafeCount(row.memberCount,"Group members",U32_MAX); assertSafeCount(row.lastActivityMs,"Group activity"); assertSafeCount(row.revision,"Group revision");
  if(row.unreadCount!==null)assertSafeCount(row.unreadCount,"Group unread",U32_MAX);
  for(const key of ["unreadPartial","ongoingCall","isOwner","isAdmin","canInvite","canEditInfo","everyoneInvites","everyoneEdits","requiresApproval","syncing","archived","updateRequired"])assertBoolean(row[key],`Group ${key}`);
  assertClosedValue(row.history,["full","from_join"],"Group history");
  return row as unknown as GroupInfo;
}
export function parseGroups(value: unknown): GroupInfo[] {
  const groups=array(value,"Groups").map(parseGroupInfo);
  if(new Set(groups.map(group=>group.groupId)).size!==groups.length)throw new BridgeValidationError("Duplicate group");
  return groups;
}
export function parseGroupCall(value: unknown): GroupCall {
  const row=record(value,"Group call");exactKeys(row,["groupId","voiceChannelId","participants","ringing","ringUntilMs","localJoined","video"],"Group call");
  assertScopedId(row.groupId,"Group call id");assertScopedId(row.voiceChannelId,"Group call channel");
  const people=array(row.participants,"Group call participants");for(const id of people)assertScopedId(id,"Group call participant");
  if(new Set(people).size!==people.length)throw new BridgeValidationError("Duplicate call participant");
  assertBoolean(row.video,"Group video");
  assertBoolean(row.ringing,"Group ringing");assertBoolean(row.localJoined,"Group joined");if(row.ringUntilMs!==null)assertSafeCount(row.ringUntilMs,"Group ring deadline");
  return row as unknown as GroupCall;
}
