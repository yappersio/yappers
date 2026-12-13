import { messageRecord, withReplies } from "./scoped-state.mjs";
import { scope, refuse } from "./scoped-context.mjs";
import { hexId, accountId, BASE_TIME_MS, previewAccountKey } from "./ids.mjs";
import { avatarImage } from "./fixtures/avatars.mjs";

/** GROUP specimens reuse the scoped preview's message, admission and voice owners. */
export function groupHandlers(context, spaces, voice) {
  const { state } = context;
  const groupKeys = new Set(), episodes = new Map();
  const params = typeof window === "undefined" ? new URLSearchParams() : new URLSearchParams(window.location.search);
  const specimen = params.get("groupState");
  const changed = id => context.invalidate(scope.spaceList(), scope.space(id));
  const room = id => { if (!groupKeys.has(id)) refuse("scoped_not_found"); return context.memberSpace(id); };
  function info(id) {
    const group = room(id), text = group.channels.find(c => c.channelType === "text"), call = group.channels.find(c => c.channelType === "voice");
    const local = context.localAccountId(), member = group.members.find(m => m.accountId === local), owner = group.ownerAccountId === local, admin = member?.isAdmin === true;
    const newest = [...text.messages].sort((a,b) => b.createdAtMs - a.createdAtMs)[0];
    return { groupId:id, name:group.name, description:group.description ?? null, textChannelId:text.channelId, voiceChannelId:call.channelId,
      memberCount:group.members.length,
      // The backend's preview: the first three other members by account id, with the profile name it holds.
      previewMembers:group.members.filter(m => m.accountId !== local).sort((a,b) => a.accountId.localeCompare(b.accountId)).slice(0,3)
        .map(m => ({accountId:m.accountId, displayName:m.displayName ?? m.searchName ?? null})), avatarOperationId:group.avatar?.operationId ?? null,
      lastActivityMs:newest?.createdAtMs ?? group.createdAtMs ?? BASE_TIME_MS, previewOperationId:newest?.createOperationId ?? null,
      unreadCount:text.unreadCount, unreadPartial:false, ongoingCall:call.participants.length > 0, revision:group.revision ?? 1,
      isOwner:owner, isAdmin:admin, canInvite:owner || admin || group.everyoneInvites !== false, canEditInfo:owner || admin || group.everyoneEdits === true, canStream:true,
      everyoneInvites:group.everyoneInvites !== false, everyoneEdits:group.everyoneEdits === true, requiresApproval:group.joinPolicy === "approval",
      history:group.historyPolicy === "from_grant" ? "from_join" : "full", syncing:group.syncing === true, archived:group.archived, keysNeedUpdate:false, locked:false };
  }
  function create(name) {
    // A group may go unnamed; the Space mock wants a name, so the group's own is set after.
    const made = spaces.scoped_create_space({name:name || "group",joinPolicy:"invite_only"}), group = context.space(made.spaceId); groupKeys.add(group.spaceId); group.name = name;
    group.productKind = "group"; group.presence = null; group.createdAtMs = Date.now(); group.everyoneInvites = true; group.everyoneEdits = false;
    group.defaultPermissions = ["view_channel","send_message","join_voice","speak","add_reactions","attach_files","stream","invite"].sort();
    group.channels[0].name = "group-chat"; group.channels[1].name = "group-call"; group.revision = 1;
    return {made,group};
  }
  if (params.has("groups")) {
    const first = create("Weekend circle").group;
    const donor = state.spaces.find(s => s.spaceId !== first.spaceId && s.channels.some(c => c.messages.length > 0));
    const source = donor?.channels.find(c => c.messages.length > 0);
    first.members = structuredClone(donor?.members ?? first.members); first.ownerAccountId = context.localAccountId(); first.roles = [];
    for (const member of first.members) { member.roleIds = []; member.isAdmin = member.accountId === accountId("aiko"); }
    first.description = "Friends, walks and weekend plans.\nArkadaşlar, yürüyüşler ve hafta sonu planları.";
    if (source) first.channels[0].messages = structuredClone(source.messages.slice(0,18));
    const entries = [["aiko",15,"Saturday walk? @Deniz",{reactions:[["\u{1f44d}",2]]}],
      [context.world.localKey,13,"Meet by the ferry at seven.",{replyTo:0}],
      ["kenji",10,"Route and packing list",{attachments:[{file:"weekend-route.pdf",type:"application/pdf",bytes:148000,state:"available"}]}],
      ["elif",8,"See you there! https://timetable.example.com/ferry",{replyTo:1,reactions:[["\u2764\ufe0f",2,true]]}]];
    const records = entries.map((entry,index) => messageRecord(first.spaceId, first.channels[0].channelId, context.world.localKey, index, entry));
    first.channels[0].messages.push(...withReplies(records, entries, context.world.localKey)); first.channels[0].unreadCount = 3;
    first.channels[1].participants = structuredClone(donor?.channels.find(c => c.channelType === "voice")?.participants?.slice(0,2) ?? []);
    episodes.set(first.spaceId,{until:Date.now()+45_000,declined:true});
    const second = create("Family / Aile").group; second.members = structuredClone(first.members.slice(0,4)); second.description = "Photos, news and everyday moments.";
    if (source) second.channels[0].messages = structuredClone(source.messages.slice(0,3)); second.channels[0].unreadCount = 1;
    // #114's one Chats list: a group with its own photo, a pair, and a group of seven without a name.
    const local = first.members.find(m => m.accountId === context.localAccountId()), others = first.members.filter(m => m !== local);
    const studio = create("Studio").group; studio.members = structuredClone([local, ...others.slice(0,4)]);
    studio.avatar = {operationId:context.nextId("avatar"),mediaType:"image/svg+xml",pixelWidth:128,pixelHeight:128,encodedBytes:2048,available:true};
    studio.avatarImage = avatarImage({from:"#7b5cff",to:"#22d3ee",glyph:"S"});
    const pair = create("Ferry plans").group; pair.members = structuredClone([local, others[0]]);
    const unnamed = create("Unnamed").group; unnamed.name = ""; unnamed.members = structuredClone([local, ...others.slice(0,6)]);
    for (const [group, entry, count] of [[studio,["kenji",30,"New poster draft is up"],2],[pair,["aiko",50,"Seven o'clock at the pier?"],0],
      [unnamed,["elif",20,"Who brings the speaker?"],4]]) {
      group.channels[0].messages = [messageRecord(group.spaceId, group.channels[0].channelId, context.world.localKey, 0, entry)];
      group.channels[0].unreadCount = count;
    }
    if (specimen === "member") { first.ownerAccountId = first.members.find(m => m.accountId !== context.localAccountId()).accountId; first.members.forEach(m => m.isAdmin = false); first.joinPolicy = "approval"; }
    if (specimen === "full") while (first.members.length < 50) first.members.push({accountId:hexId(`group-member:${first.members.length}`),membershipOperationId:context.nextId("membership"),isAdmin:false,roleIds:[]});
    if (specimen === "syncing") first.syncing = true;
    if (specimen === "archived") first.archived = true;
    const initial = {version:1,mode:params.has("groupModeChoice") ? null : "lite",pinned:[`group:${first.spaceId}`,`dm:${accountId("aiko")}`],archived:[],muted:[],lastChat:null,lastSpace:"/spaces"};
    const preferenceKey = previewAccountKey(`hub.chats.v1:${context.localAccountId()}`);
    if (!params.has("groupPersist") || !window.localStorage.getItem(preferenceKey)) window.localStorage.setItem(preferenceKey,JSON.stringify(initial));
    context.groupSpecimen = {first:first.spaceId,second:second.spaceId};
  }
  const commands = {
    scoped_list_groups: () => { if(specimen === "error") refuse("scoped_storage_unavailable"); if(specimen === "empty") return []; return state.spaces.filter(s => groupKeys.has(s.spaceId) && s.members.some(m => m.accountId === context.localAccountId())).map(s => info(s.spaceId)); },
    scoped_groups_page: args => { const groups = commands.scoped_list_groups().filter(g => !args.after || g.groupId > args.after).sort((a,b) => a.groupId.localeCompare(b.groupId)); const page = groups.slice(0,args.limit ?? 100); return {groups:page,next:groups.length > page.length ? page.at(-1)?.groupId : null}; },
    scoped_group_info: args => info(args.groupId),
    scoped_group_members: args => spaces.scoped_space_members_page({...args,spaceId:args.groupId}),
    scoped_create_group: args => { if(args.members.length > 49) refuse("scoped_space_full"); const {made,group} = create(args.name); return {genesisOperationId:made.genesisOperationId,group:info(group.spaceId),invitations:[...new Set(args.members)].map(id => commands.scoped_group_invite({groupId:group.spaceId,accountId:id}))}; },
    scoped_group_invite: args => { const group = info(args.groupId); if(group.memberCount >= 50) refuse("scoped_space_full"); const pending = group.requiresApproval && !group.isAdmin && !group.isOwner; const ticket = spaces.scoped_create_invite_link({spaceId:args.groupId,targetAccountId:args.accountId}); return {accountId:args.accountId,operationId:ticket.inviteOperationId,pendingApproval:pending,linkText:pending ? null : ticket.linkText,failed:false}; },
    scoped_update_group_info: args => { const group = room(args.groupId); if(args.name !== null) group.name = args.name; if(args.description !== null) group.description = args.description; group.revision++; changed(group.spaceId); return {operationId:context.nextId("group-info")}; },
    scoped_group_settings: args => { const group = room(args.groupId); group.everyoneInvites = args.everyoneInvites; group.everyoneEdits = args.everyoneEdits; group.joinPolicy = args.approval ? "approval" : "invite_only"; group.historyPolicy = args.fullHistory ? "all_retained" : "from_grant"; group.revision++; changed(group.spaceId); return null; },
    scoped_group_approvals: () => [],
    scoped_approve_group_request: () => ({operationId:context.nextId("group-approved"),linkText:null}),
    scoped_deny_group_request: () => ({operationId:context.nextId("group-denied")}),
    scoped_create_group_link: args => { if(info(args.groupId).memberCount >= 50) refuse("scoped_space_full"); const result = spaces.scoped_create_join_link({...args,spaceId:args.groupId}); return {...result,pendingApproval:false}; },
    scoped_group_approved_link_text: args => spaces.scoped_join_link_text({spaceId:args.groupId,linkOperationId:args.approved}),
    scoped_group_action: args => { const group = room(args.groupId), local = context.localAccountId(); if(args.action === "leave") group.members = group.members.filter(m => m.accountId !== local); if(args.action === "delete") group.archived = true; if(args.action === "kick" || args.action === "ban") group.members = group.members.filter(m => m.accountId !== args.accountId); if(args.action === "appoint_admin" || args.action === "remove_admin") { const member = group.members.find(m => m.accountId === args.accountId); if(member) member.isAdmin = args.action === "appoint_admin"; } if(args.action === "transfer") group.ownerAccountId = args.accountId; group.revision++; changed(group.spaceId); return {kind:"one",result:{operationId:context.nextId("group-action")}}; },
    scoped_group_call: args => { const group = room(args.groupId), call = group.channels.find(c => c.channelType === "voice"), episode = episodes.get(group.spaceId); return {video:call.participants.some(p=>p.video===true),groupId:group.spaceId,voiceChannelId:call.channelId,participants:[...new Set(call.participants.map(p => p.accountId))],localJoined:call.participants.some(p => p.accountId === context.localAccountId()),ringing:call.participants.length > 0 && !!episode && !episode.declined && !episode.quiet && Date.now() < episode.until,ringUntilMs:episode?.until ?? null}; },
    scoped_group_call_attention: args => { room(args.groupId); const episode = episodes.get(args.groupId); if(episode) episode.quiet = args.muted || args.dnd; return null; },
    scoped_decline_group_call: args => { const episode = episodes.get(args.groupId); if(episode) episode.declined = true; changed(args.groupId); return null; },
    scoped_join_group_call: args => { const group = info(args.groupId); voice.scoped_voice_join({spaceId:group.groupId,channelId:group.voiceChannelId,video:args.video}); const episode = episodes.get(group.groupId); if(episode) episode.declined = true; else episodes.set(group.groupId,{until:Date.now()+45_000,declined:false}); changed(group.groupId); return voice.scoped_voice_state(); },
  };
  const list = spaces.scoped_list_spaces, dashboard = spaces.scoped_spaces_dashboard;
  spaces.scoped_list_spaces = args => { const result = list(args); return {...result,spaces:result.spaces.filter(s => !groupKeys.has(s.spaceId)),syncing:result.syncing.filter(s => !groupKeys.has(s.spaceId))}; };
  spaces.scoped_spaces_dashboard = args => { const result = dashboard(args); return {...result,spaces:result.spaces.filter(s => !groupKeys.has(s.spaceId))}; };
  return {commands,controls:{ids:() => context.groupSpecimen,ring:id => { const group = room(id), call = group.channels.find(c => c.channelType === "voice"); if(!call.participants.length) call.participants.push({accountId:accountId("aiko"),deviceId:hexId("device:aiko"),deviceGeneration:1,muted:false,deafened:false,joinedAtMs:Date.now(),joinId:context.nextId("voice-join"),speaking:false}); episodes.set(id,{until:Date.now()+45_000,declined:false}); changed(id); }}};
}
