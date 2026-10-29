import { parseScopedOperationResponse } from "./scopedValidation";
import { parseGroupInvitation, parseCreatedGroup, parseGroupsPage,   parseGroupAction, parseGroupApprovals, parseApprovedGroupRequest, parseCreatedGroupLink } from "./groupDto";
import { describe, expect, it } from "vitest";
import { parseGroupCall, parseGroupInfo, parseGroups } from "./groupDto";
const id=(n:number)=>n.toString(16).padStart(64,"0");
const group={groupId:id(1),name:"Friends",description:null,textChannelId:id(2),voiceChannelId:id(3),memberCount:50,avatarOperationId:null,lastActivityMs:123,previewOperationId:null,unreadCount:null,unreadPartial:true,ongoingCall:false,revision:1,isOwner:false,isAdmin:false,canInvite:true,canEditInfo:false,everyoneInvites:true,everyoneEdits:false,requiresApproval:false,history:"full",syncing:false,archived:false,updateRequired:false};
describe("current GROUP bridge shapes",()=>{
 it("retains honest unknown unread and permits protocol concurrency overshoot",()=>{expect(parseGroupInfo({...group,memberCount:51})).toEqual({...group,memberCount:51});});
 it("refuses missing/extra fields, unknown history, colliding slots and oversize info",()=>{const {history:_,...missing}=group;for(const value of [missing,{...group,extra:1},{...group,history:"old"},{...group,voiceChannelId:id(2)},{...group,name:"ü".repeat(65)},{...group,unreadCount:-1}])expect(()=>parseGroupInfo(value)).toThrow();});
 it("refuses duplicate room and participant identities",()=>{expect(()=>parseGroups([group,group])).toThrow();expect(()=>parseGroupCall({groupId:id(1),voiceChannelId:id(3),participants:[id(4),id(4)],ringing:true,ringUntilMs:123,localJoined:false})).toThrow();});
});

it("validates group command response payloads with the existing group decoder", () => {
  const invitation = { accountId: id(4), operationId: null, pendingApproval: true, linkText: null, failed: false };
  expect(parseGroupInvitation(invitation)).toEqual(invitation);
  const created = { genesisOperationId: id(5), group, invitations: [invitation] };
  expect(parseCreatedGroup(created)).toEqual(created);
  expect(parseGroupsPage({ groups: [group], next: null })).toEqual({ groups: [group], next: null });
  expect(parseGroupAction({ kind: "one", result: { operationId: id(5) } })).toEqual({ kind: "one", result: { operationId: id(5) } });
  expect(parseGroupAction({ kind: "many", result: { operationIds: [id(5)] } })).toEqual({ kind: "many", result: { operationIds: [id(5)] } });
  expect(parseGroupApprovals([{ operationId: id(5), issuer: id(4), target: null, requestedAtMs: 0, kind: "link" }])).toHaveLength(1);
  expect(parseApprovedGroupRequest({ operationId: id(5), linkText: null }).linkText).toBeNull();
  expect(parseCreatedGroupLink({ linkOperationId: id(5), linkText: null, pendingApproval: true }).pendingApproval).toBe(true);
  for (const parse of [parseGroupInvitation, parseCreatedGroup, parseGroupsPage,     parseGroupAction, parseGroupApprovals, parseApprovedGroupRequest, parseCreatedGroupLink]) {
    expect(() => parse({})).toThrow();
  }
});

it("rejects loose operation responses and empty group action results", () => {
  expect(() => parseScopedOperationResponse({ operationId: id(5), extra: true })).toThrow();
  expect(() => parseGroupAction({ kind: "many", result: { operationIds: [] } })).toThrow();
});
