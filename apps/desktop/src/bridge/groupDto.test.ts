import { describe, expect, it } from "vitest";
import { parseGroupCall, parseGroupInfo, parseGroups } from "./groupDto";
const id=(n:number)=>n.toString(16).padStart(64,"0");
const group={groupId:id(1),name:"Friends",description:null,textChannelId:id(2),voiceChannelId:id(3),memberCount:50,avatarOperationId:null,lastActivityMs:123,previewOperationId:null,unreadCount:null,unreadPartial:true,ongoingCall:false,revision:1,isOwner:false,isAdmin:false,canInvite:true,canEditInfo:false,canStream:false,everyoneInvites:true,everyoneEdits:false,requiresApproval:false,history:"full",syncing:false,archived:false,updateRequired:false};
describe("current GROUP bridge shapes",()=>{
 it("retains honest unknown unread and permits protocol concurrency overshoot",()=>{expect(parseGroupInfo({...group,memberCount:51})).toEqual({...group,memberCount:51});});
 it("refuses missing/extra fields, unknown history, colliding slots and oversize info",()=>{const {history:_,...missing}=group;for(const value of [missing,{...group,extra:1},{...group,history:"old"},{...group,voiceChannelId:id(2)},{...group,name:"ü".repeat(65)},{...group,unreadCount:-1}])expect(()=>parseGroupInfo(value)).toThrow();});
 it("refuses duplicate room and participant identities",()=>{expect(()=>parseGroups([group,group])).toThrow();expect(()=>parseGroupCall({video:false,groupId:id(1),voiceChannelId:id(3),participants:[id(4),id(4)],ringing:true,ringUntilMs:123,localJoined:false})).toThrow();});
});

it("refuses a non-boolean stream standing or call kind", () => {
  expect(() => parseGroupInfo({ ...group, canStream: "yes" })).toThrow();
  expect(() => parseGroupCall({ video: 1, groupId: id(1), voiceChannelId: id(3),
    participants: [], ringing: false, ringUntilMs: null, localJoined: false })).toThrow();
});
