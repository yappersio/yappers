import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import {
  MoreHorizontal, UserPlus, Users, Images, Paintbrush, LogOut, Trash2, Settings,
} from "lucide-react";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { groupAction, groupApprovals, groupLinks, groupLinkText, createGroupLink, inviteToGroup, approveGroupRequest, denyGroupRequest, approveGroupJoin, denyGroupJoin, revokeGroupLink, setGroupSettings, updateGroupInfo, type GroupInfo, type GroupApproval } from "../../bridge/groupsBridge";
import type { ScopedJoinLinkSummary } from "../../bridge/scopedJoinBridge";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { ContextSlot } from "../../app/shell/RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileConversationActions } from "../../mobile/MobileConversationActions";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { useCurrentSession } from "../../state/session/currentSession";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { useGroupsCopy } from "./groupsCopy";
import { refreshGroups } from "./groupData";
import { GroupPhoto, GroupPhotoEditor } from "./GroupPhoto";
import { useChatPreferences } from "./chatPreferences";
import { chatMuted, muteChatFor, unmuteChat } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";

export function GroupInfoSheet({accountId,info,contacts,members,localName,onClose,onShared}:{accountId:string;info:GroupInfo;contacts:readonly ContactSnapshot[];members:readonly ScopedSpaceMember[];localName:string|null;onClose():void;onShared():void}) {
  const {localeTag,messages}=useI18n();
  const copy=useGroupsCopy(), confirm=useConfirm(), navigate=useNavigate();
  const [tab,setTab]=useState<"members"|"invite"|"settings">("members"), [busy,setBusy]=useState(false), [error,setError]=useState<string|null>(null);
  const [name,setName]=useState(info.name), [description,setDescription]=useState(info.description ?? "");
  const [flags,setFlags]=useState({invites:info.everyoneInvites,edits:info.everyoneEdits,approval:info.requiresApproval,history:info.history==="full"});
  const [links,setLinks]=useState<ScopedJoinLinkSummary[]>([]), [requests,setRequests]=useState<GroupApproval[]>([]), [text,setText]=useState<string|null>(null);
  const [expiry,setExpiry]=useState("7"), [limit,setLimit]=useState(""), [linkApproval,setLinkApproval]=useState(false);
  const infoDirty=useRef(new Set<string>());
  const live=useRef(true), dirty=useRef(new Set<string>()), prefs=useChatPreferences(accountId);
  useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
  const session=useCurrentSession();
  useEffect(()=>{if(!session?.current())onClose();},[session?.epoch]);
  const current=()=>live.current && session?.accountId===accountId && session.current();
  const admin=info.isOwner||info.isAdmin, mutable=!info.archived&&!info.syncing&&!info.updateRequired;
  useEffect(()=> {
    setFlags(f=>({invites:dirty.current.has("invites")?f.invites:info.everyoneInvites,edits:dirty.current.has("edits")?f.edits:info.everyoneEdits,approval:dirty.current.has("approval")?f.approval:info.requiresApproval,history:dirty.current.has("history")?f.history:info.history==="full"}));
  },[info.revision,info.everyoneInvites,info.everyoneEdits,info.requiresApproval,info.history]);
  useEffect(()=>{if(!infoDirty.current.has("name"))setName(info.name);if(!infoDirty.current.has("description"))setDescription(info.description ?? "");},[info.name,info.description]);
  async function readInvites() {
    const result=await groupLinks(info.groupId);if(current())setLinks(result.links);
    if(admin) {const queue=await groupApprovals(info.groupId);if(current())setRequests(queue);}
  }
  useEffect(()=>{if(tab==="invite" && mutable) void readInvites().catch(()=>{if(current())setError(copy.failed);});},[tab,info.revision]);
  async function run(action:()=>Promise<unknown>) {if(busy)return;setBusy(true);setError(null);try{await action();if(current()){refreshGroups();if(tab==="invite")await readInvites();}}catch(failure){if(current())setError(commandErrorCode(failure)==="scoped_space_full" ? copy.full : copy.failed);}finally{if(current())setBusy(false);}}
  async function destructive(title:string,label:string,action:()=>Promise<unknown>,detail=info.name) {
    const result=await confirm({title,description:detail,confirmLabel:label,cancelLabel:copy.cancel,tone:"danger",target:{key:`${accountId}:${info.groupId}`,isCurrent:current},action:async()=>{try{await action();return{ok:true};}catch{return{ok:false,message:copy.failed};}}});
    if(result.status==="confirmed"&&current())refreshGroups();
  }
  const nameOf=(member:ScopedSpaceMember)=>member.isLocal ? localName ?? copy.member : contacts.find(c=>c.accountId===member.accountId)?.profile?.displayName ?? member.displayName ?? copy.member;
  const key=`group:${info.groupId}` as const, muted=chatMuted(useNotificationPreferences(state=>state.preferences),prefs.muted,key);
  const flag=(id:keyof typeof flags,value:boolean)=>{dirty.current.add(id);setFlags(f=>({...f,[id]:value}));};
  const mobile = isMobileRuntime();
  const exit = () => destructive(info.isOwner ? copy.deleteAsk : copy.leaveAsk,
    info.isOwner ? copy.delete : copy.leave, async () => {
      await groupAction(info.groupId, info.isOwner ? "delete" : "leave");
      onClose();
      void navigate("/messages/classic", { state: productLocationState(accountId) });
    });
  const content = <>
    {mobile && <MobileConversationActions actions={[
      { id: "members", label: copy.members, icon: <Users size={20} />,
        run: () => setTab("members") },
      { id: "shared", label: messages.sharedContent.title, icon: <Images size={20} />,
        run: onShared },
      { id: "appearance", label: messages.messages.appearanceTitle, icon: <Paintbrush size={20} />,
        run: () => { onClose(); void navigate("/settings/appearance",
          { state: productLocationState(accountId) }); } },
      ...(info.canInvite && mutable ? [{ id: "invite", label: copy.invite,
        icon: <UserPlus size={20} />, run: () => setTab("invite") }] : []),
      ...((info.canEditInfo || admin) && mutable ? [{ id: "settings", label: copy.settings,
        icon: <Settings size={20} />, run: () => setTab("settings") }] : []),
      { id: "leave", label: info.isOwner ? copy.delete : copy.leave,
        icon: info.isOwner ? <Trash2 size={20} /> : <LogOut size={20} />,
        danger: true, disabled: busy, run: () => { void exit(); } },
    ]} />}
    <div className="group-info-identity"><GroupPhoto info={info} size="2xl"/><div><h2 dir="auto">{info.name}</h2><p>{info.memberCount}/50 · {copy.members}</p></div></div>
    {info.description&&<p className="group-info-description" dir="auto">{info.description}</p>}
    {!mobile && <div className="group-info-tabs">
      <HubButton onClick={() => setTab("members")} aria-pressed={tab === "members"}>
        {copy.members}
      </HubButton>
      {info.canInvite && mutable && <HubButton icon={<UserPlus size={16} />}
        onClick={() => setTab("invite")} aria-pressed={tab === "invite"}>{copy.invite}</HubButton>}
      {(info.canEditInfo || admin) && mutable && <HubButton onClick={() => setTab("settings")}
        aria-pressed={tab === "settings"}>{copy.settings}</HubButton>}
      <HubButton onClick={onShared}>{copy.media}</HubButton>
    </div>}
    {tab==="members" ? <><HubSwitch checked={muted} label={copy.mute} onCheckedChange={()=>{if(muted)unmuteChat(accountId,key);else muteChatFor(accountId,key,"forever");}}/>
      <ul className="group-member-list">{members.map(member=> {
        const items:HubMenuEntry[]=[];
        if(admin&&!member.isOwner&&!member.isLocal) {
          items.push({id:"remove",label:copy.remove,onSelect:()=>destructive(copy.removeAsk,copy.remove,()=>groupAction(info.groupId,"kick",member.accountId),nameOf(member))});
          items.push({id:"ban",label:copy.ban,onSelect:()=>destructive(copy.removeAsk,copy.ban,()=>groupAction(info.groupId,"ban",member.accountId),nameOf(member))});
        }
        if(info.isOwner&&!member.isLocal) {
          items.push({id:"admin",label:member.isAdmin?copy.demote:copy.appoint,onSelect:()=>run(()=>groupAction(info.groupId,member.isAdmin?"remove_admin":"appoint_admin",member.accountId))});
          items.push({id:"transfer",label:copy.transfer,onSelect:()=>destructive(copy.transferAsk,copy.transfer,()=>groupAction(info.groupId,"transfer",member.accountId),nameOf(member))});
        }
        return <li key={member.accountId}><HubAvatar seed={member.accountId} name={nameOf(member)} size="lg" standalone={false}/><span dir="auto">{nameOf(member)}<small>{member.isOwner?copy.owner:member.isAdmin?copy.admin:copy.member}</small></span>{items.length>0&&<HubMenu label={copy.info} items={items} trigger={{kind:"icon",icon:<MoreHorizontal size={18}/>}}/>}</li>;
      })}</ul></>
    : tab==="settings" ? <div className="group-form">
      {info.canEditInfo&&<><GroupPhotoEditor accountId={accountId} info={info}/><HubField label={copy.name}><HubTextField value={name} maxLength={128} onChange={e=>{infoDirty.current.add("name");setName(e.target.value);}}/></HubField><HubField label={copy.description}><HubTextArea value={description} maxLength={1024} rowsMin={3} onChange={e=>{infoDirty.current.add("description");setDescription(e.target.value);}}/></HubField>
      <HubButton disabled={busy || !name.trim() || new TextEncoder().encode(name.trim()).length>128 || new TextEncoder().encode(description.trim()).length>1024 || (name.trim()===info.name&&description.trim()===(info.description??""))} onClick={()=>void run(async()=>{await updateGroupInfo(info.groupId,name.trim()===info.name ? null : name.trim(),description.trim()===(info.description??"")?null:description.trim());infoDirty.current.clear();})}>{copy.save}</HubButton></>}
      {admin&&<><HubSwitch label={copy.everyoneInvites} checked={flags.invites} onCheckedChange={v=>flag("invites",v)}/><HubSwitch label={copy.everyoneEdits} checked={flags.edits} onCheckedChange={v=>flag("edits",v)}/><HubSwitch label={copy.approval} checked={flags.approval} onCheckedChange={v=>flag("approval",v)}/>{!flags.approval&&<p className="group-caption">{copy.approvalOff}</p>}<HubSwitch label={copy.fullHistory} description={!flags.history ? copy.fromJoin : undefined} checked={flags.history} onCheckedChange={v=>flag("history",v)}/>
      <HubButton disabled={busy||dirty.current.size===0} onClick={()=>void run(async()=>{await setGroupSettings(info.groupId,flags.invites,flags.edits,flags.approval,flags.history);dirty.current.clear();})}>{copy.save}</HubButton></>}
    </div> : <div className="group-invites">
      <section className="group-info-section" aria-label={copy.invitePeople}>
        <div className="group-section-heading"><h3>{copy.invitePeople}</h3></div>
        <div className="group-contact-picker">{contacts.filter(c=>c.state==="accepted"&&!members.some(m=>m.accountId===c.accountId)).map(c=><div key={c.accountId} className="group-invite-result"><span>{c.profile?.displayName ?? copy.member}</span><HubButton disabled={busy} onClick={()=>void run(async()=>{const invite=await inviteToGroup(info.groupId,c.accountId);if(current()){setText(invite.linkText);if(invite.pendingApproval)setError(copy.pending);}})}>{copy.invite}</HubButton></div>)}</div>
      </section>
      <section className="group-info-section" aria-label={copy.createLink}>
        <div className="group-section-heading"><h3>{copy.createLink}</h3></div>
        <div className="group-form">
          <HubSelect label={copy.expiry} value={expiry} onValueChange={setExpiry} placeholder={copy.expiry} options={[{value:"1",label:copy.oneDay},{value:"7",label:copy.sevenDays},{value:"30",label:copy.thirtyDays},{value:"none",label:copy.never}]}/>
          <HubField label={copy.useLimit}><HubNumberField value={limit === "" ? 0 : Number(limit)} min={0} max={65535}
            format={value => value === 0 ? copy.unlimited : String(value)} onCommit={value => setLimit(value === 0 ? "" : String(value))}
            decrementLabel={messages.ui.numberField.decrement} incrementLabel={messages.ui.numberField.increment} /></HubField>
          <HubSwitch label={copy.linkApproval} checked={linkApproval} onCheckedChange={setLinkApproval}/>
        </div>
        <div className="group-section-actions"><HubButton variant="primary" disabled={busy || (limit!=="" && (!Number.isInteger(Number(limit)) || Number(limit)<1 || Number(limit)>65535))} onClick={()=>void run(async()=>{const link=await createGroupLink(info.groupId,expiry==="none" ? null : Number(expiry)*24*60*60*1000,limit==="" ? null : Number(limit),linkApproval);if(current()){setText(link.linkText);if(link.pendingApproval)setError(copy.pending);}})}>{copy.createLink}</HubButton></div>
        {text&&<div className="group-share-text"><HubTextField aria-label={copy.copyInvite} value={text} readOnly/><HubButton onClick={()=>void navigator.clipboard.writeText(text).catch(()=>setError(copy.failed))}>{copy.copyInvite}</HubButton></div>}
      </section>
      <section className="group-info-section" aria-label={copy.links}>
        <div className="group-section-heading"><h3>{copy.links}</h3></div>
        {links.length===0 ? <p className="group-section-empty">{copy.noLinks}</p> : links.map(link=><div key={link.linkOperationId} className="group-link-card">
          <div><strong>{link.admits ? copy.activeLink : copy.inactiveLink}</strong><span>{copy.uses}: {new Intl.NumberFormat(localeTag).format(link.uses)} / {link.maxUses===null ? copy.unlimited : new Intl.NumberFormat(localeTag).format(link.maxUses)}</span><span>{link.expiresAtMs===null ? copy.never : `${copy.expiry}: ${new Intl.DateTimeFormat(localeTag,{dateStyle:"short",timeStyle:"short"}).format(link.expiresAtMs)}`}</span>{link.requiresApproval&&<span>{copy.linkApproval}</span>}</div>
          <div className="group-section-actions">{link.own&&<HubButton disabled={busy||!link.admits} onClick={()=>void run(async()=>{const result=await groupLinkText(info.groupId,link.linkOperationId);if(current())setText(result.linkText);})}>{copy.copyInvite}</HubButton>}{admin&&<HubButton variant="quiet" disabled={busy} onClick={()=>void destructive(copy.revokeAsk,copy.revoke,()=>revokeGroupLink(info.groupId,link.linkOperationId))}>{copy.revoke}</HubButton>}</div>
        </div>)}
      </section>
      {admin&&<section className="group-info-section" aria-label={copy.approvals}>
        <div className="group-section-heading"><h3>{copy.approvals}</h3></div>
        {requests.length===0 ? <p className="group-section-empty">{copy.noRequests}</p> : requests.map(request=><div key={`${request.kind}:${request.operationId}`} className="group-invite-result"><div className="group-approval-who"><span>{contacts.find(c=>c.accountId===request.target)?.profile?.displayName ?? copy.member}</span>{request.target!==null&&<AccountIdentity accountId={request.target} spaceId={info.groupId}/>}</div><HubButton disabled={busy} onClick={()=>void run(async()=>{if(request.kind==="join"&&request.target)await approveGroupJoin(info.groupId,request.target);else {const result=await approveGroupRequest(info.groupId,request.operationId,request.kind==="invite"?"invite":"link");if(current())setText(result.linkText);}})}>{copy.approve}</HubButton><HubButton disabled={busy} onClick={()=>void run(()=>request.kind==="join"&&request.target ? denyGroupJoin(info.groupId,request.target) : denyGroupRequest(info.groupId,request.operationId))}>{copy.deny}</HubButton></div>)}
      </section>}
    </div>}
    {!mobile && <div className="group-danger-actions">
      {info.isOwner && <p className="group-caption">{copy.ownerLeave}</p>}
      <HubButton variant="danger" onClick={() => void exit()}>
        {info.isOwner ? copy.delete : copy.leave}
      </HubButton>
    </div>}
  </>;
  if (mobile) return <ContextSlot title={copy.info} titleName={info.name}>
    <div className="group-info-drawer">{error && <p role="alert">{error}</p>}{content}</div>
  </ContextSlot>;
  return <HubDialog open onClose={onClose} title={copy.info} closeLabel={copy.close}
    size="lg" dismissLocked={busy} feedback={error ? <p role="alert">{error}</p> : null}>
    {content}
  </HubDialog>;
}
