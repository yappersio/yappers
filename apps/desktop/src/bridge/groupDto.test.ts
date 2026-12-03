import { describe, expect, it } from "vitest";
import {
  parseGroupInvitation, parseCreatedGroup, parseGroupAction, parseGroupApprovals,
  parseApprovedGroupRequest, parseCreatedGroupLink, parseGroupCall, parseGroupInfo, parseGroups,
} from "./groupDto";
const id=(n:number)=>n.toString(16).padStart(64,"0");
const group={groupId:id(1),name:"Friends",description:null,textChannelId:id(2),voiceChannelId:id(3),memberCount:50,previewMembers:[{accountId:id(7),displayName:"Aiko"},{accountId:id(8),displayName:null}],avatarOperationId:null,lastActivityMs:123,previewOperationId:null,unreadCount:null,unreadPartial:true,ongoingCall:false,revision:1,isOwner:false,isAdmin:false,canInvite:true,canEditInfo:false,canStream:false,everyoneInvites:true,everyoneEdits:false,requiresApproval:false,history:"full",syncing:false,archived:false,keysNeedUpdate:false,locked:false};
describe("current GROUP bridge shapes",()=>{
 it("accepts an unnamed group",()=>{expect(parseGroupInfo({...group,name:""}).name).toBe("");});
 it("retains honest unknown unread and permits protocol concurrency overshoot",()=>{expect(parseGroupInfo({...group,memberCount:51})).toEqual({...group,memberCount:51});});
 it("refuses missing/extra fields, unknown history, colliding slots and oversize info",()=>{const {history:_,...missing}=group;for(const value of [missing,{...group,extra:1},{...group,history:"old"},{...group,voiceChannelId:id(2)},{...group,name:"ü".repeat(65)},{...group,unreadCount:-1},{...group,name:" Friends"},{...group,previewMembers:[1,2,3,4].map(n=>({accountId:id(n+10),displayName:null}))},{...group,previewMembers:[{accountId:id(7),displayName:null},{accountId:id(7),displayName:null}]},{...group,previewMembers:[{accountId:"me",displayName:null}]}])expect(()=>parseGroupInfo(value)).toThrow();});
 it("refuses duplicate room and participant identities",()=>{expect(()=>parseGroups([group,group])).toThrow();expect(()=>parseGroupCall({video:false,groupId:id(1),voiceChannelId:id(3),participants:[id(4),id(4)],ringing:true,ringUntilMs:123,localJoined:false})).toThrow();});
});

it("refuses a non-boolean stream standing or call kind", () => {
  expect(() => parseGroupInfo({ ...group, canStream: "yes" })).toThrow();
  expect(() => parseGroupCall({ video: 1, groupId: id(1), voiceChannelId: id(3),
    participants: [], ringing: false, ringUntilMs: null, localJoined: false })).toThrow();
});

it("validates group command response payloads with the existing group decoder", () => {
  const invitation = { accountId: id(4), operationId: null, pendingApproval: true, linkText: null, failed: false };
  expect(parseGroupInvitation(invitation)).toEqual(invitation);
  const created = { genesisOperationId: id(5), group, invitations: [invitation] };
  expect(parseCreatedGroup(created)).toEqual(created);
  expect(parseGroupAction({ kind: "one", result: { operationId: id(5) } })).toEqual({ kind: "one", result: { operationId: id(5) } });
  expect(parseGroupAction({ kind: "many", result: { operationIds: [id(5)] } })).toEqual({ kind: "many", result: { operationIds: [id(5)] } });
  expect(parseGroupApprovals([{ operationId: id(5), issuer: id(4), target: null, requestedAtMs: 0, kind: "link" }])).toHaveLength(1);
  expect(parseApprovedGroupRequest({ operationId: id(5), linkText: null }).linkText).toBeNull();
  expect(parseCreatedGroupLink({ linkOperationId: id(5), linkText: null, pendingApproval: true }).pendingApproval).toBe(true);
  for (const parse of [parseGroupInvitation, parseCreatedGroup, parseGroupAction,
    parseGroupApprovals, parseApprovedGroupRequest, parseCreatedGroupLink]) {
    expect(() => parse({})).toThrow();
  }
});

it("rejects empty group action results", () => {
  expect(() => parseGroupAction({ kind: "many", result: { operationIds: [] } })).toThrow();
});
