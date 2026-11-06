import { Archive, ArchiveRestore, BellOff, MessageCirclePlus, MoreHorizontal, Pin, Plus, UserPlus, Users } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Link, useNavigate } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { chatMuteEntries, chatMuted } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubMenu, HubContextMenu, type HubContextMenuTargetProps } from "../../shared/ui/primitive/HubMenu";
import { useGroupSearch } from "./useGroupSearch";
import { useChatRows } from "./useChatRows";
import { useDmSummaryVisibility } from "../messages/useDmSummaries";
import { orderedChats, chatRoute, badgeLabel, archivedChats } from "./chatModel";
import { useChatPreferences, toggleChatFlag } from "./chatPreferences";
import { useGroups } from "./groupData";
import { useGroupsCopy } from "./groupsCopy";
import { GroupPhoto } from "./GroupPhoto";
import { CreateGroupSheet } from "./CreateGroupSheet";
import { useAddPerson } from "../people/useAddPerson";
import { MobileTabHeader, useMobileTab } from "../../mobile/MobileTabHeader";
import { MobileFriendCodeDialog } from "../../mobile/MobileFriendCode";
import "./groups.css";

export function ChatList({ accountId, contacts }: { accountId:string; contacts:readonly ContactSnapshot[] }) {
  const navigate=useNavigate();
  const mobile=isMobileRuntime();
  const copy=useGroupsCopy(), {localeTag,messages}=useI18n();
  const addPerson=useAddPerson(accountId);
  // The phone's Chats tab puts the title, search and "+" in the shared tab bar; in a drawer the list keeps its own.
  const tabBar=useMobileTab()==="messages";
  const notices=useNotificationPreferences(state=>state.preferences);
  const prefs=useChatPreferences(accountId), data=useGroups(accountId), rows=useChatRows(accountId,contacts);
  const [query,setQuery]=useState(""), [archived,setArchived]=useState(false), [create,setCreate]=useState(false), [codeOpen,setCodeOpen]=useState(false);
  const hits=useGroupSearch(accountId,data.groups,query);
  const archivedRows=archivedChats(rows,prefs);
  // Unarchiving or deleting the last archived chat leaves the archive for the main list.
  if(archived && archivedRows.length===0) setArchived(false);
  const shown=useMemo(()=>{const searchable=rows.map(row=>row.key.startsWith("group:") && hits[row.key.slice(6)] ? {...row,preview:hits[row.key.slice(6)]} : row);return orderedChats(searchable,prefs,query,localeTag,archived);},[rows,prefs,query,localeTag,archived,hits]);
  const root=useRef<HTMLElement>(null), body=useRef<HTMLUListElement>(null), scroll=useRef<HTMLElement|null>(null);
  const [origin,setOrigin]=useState(0), [,rebind]=useState(0);
  const virtual=shown.length>60;
  const list=useVirtualizer({enabled:virtual,count:shown.length,getScrollElement:()=>scroll.current,getItemKey:i=>shown[i].key,estimateSize:()=>100,overscan:6,scrollMargin:origin,initialRect:{width:360,height:640}});
  useDmSummaryVisibility(accountId, (virtual ? list.getVirtualItems().map(item => shown[item.index]!) : shown)
    .filter(row => row.key.startsWith("dm:")).map(row => row.key.slice(3)));
  useEffect(()=>{if(!virtual || !body.current)return;const owner=root.current?.closest<HTMLElement>(".mobile-main-list,.mobile-nav-body,[data-region=nav]");if(!owner)return;scroll.current=owner;rebind(n=>n+1);const measure=()=>setOrigin(body.current!.getBoundingClientRect().top-owner.getBoundingClientRect().top+owner.scrollTop);measure();const observer=new ResizeObserver(measure);observer.observe(owner);return()=>{observer.disconnect();scroll.current=null;};},[virtual]);
  const archivedBadge=badgeLabel({count:archivedRows.reduce((n,r)=>n+(r.unread ?? 0),0),partial:archivedRows.some(r=>r.partial||r.unread===null)},localeTag);
  const startChat=()=>void navigate("/people",{state:productLocationState(accountId)});
  const newItems=[{id:"direct",label:copy.newChat,onSelect:startChat},{id:"group",label:copy.create,onSelect:()=>setCreate(true)},
    {id:"person",label:messages.people.addFriend,onSelect:()=>addPerson()},
    ...(mobile ? [{id:"code",label:messages.shortCodes.friendCodeTitle,onSelect:()=>setCodeOpen(true)}] : [])];
  // A tab with no chat at all is the start of one (0.0.1 mobile m8), never a faint caption.
  const firstChat=tabBar && !archived && !data.loading && query==="" && shown.length===0;
  return <section ref={root} className="group-chat-list" aria-label={copy.chats}>
    {tabBar && <MobileTabHeader tab="messages" search={{label:copy.search,clearLabel:copy.close,value:query,onValueChange:setQuery}}
      action={<HubMenu label={copy.newChat} trigger={{kind:"icon",icon:<Plus size={24}/>}} items={newItems}/>}/>}
    {(!tabBar || archived) && <div className="group-list-toolbar"><strong data-type="section-label">{archived ? copy.archived : copy.chats}</strong>{!tabBar && <HubMenu label={copy.newChat} trigger={{kind:"icon",icon:<Plus size={16}/>,size:"compact"}} items={newItems}/>}</div>}
    {!tabBar && <HubSearchField label={copy.search} placeholder={copy.search} clearLabel={copy.close} value={query} onValueChange={setQuery} />}
    {archivedRows.length>0 && <HubButton icon={archived ? <ArchiveRestore size={18}/> : <Archive size={18}/>} onClick={()=>setArchived(!archived)}>{archived ? copy.back : copy.archived}{!archived && archivedBadge!==null ? ` · ${archivedBadge}` : ""}</HubButton>}
    {data.errorCode && <p role="alert">{copy.failed}</p>}
    {data.loading && <p aria-live="polite">{copy.syncing}</p>}
    {firstChat ? <HubEmptyState className="group-chat-empty" kind="no-messages-dm" size="page" title={copy.emptyTitle} description={copy.emptyLine}
      actions={<><HubButton variant="primary" icon={<MessageCirclePlus aria-hidden="true" size={16}/>} onClick={startChat}>{copy.startChat}</HubButton>
        <HubButton variant="secondary" icon={<UserPlus aria-hidden="true" size={16}/>} onClick={()=>addPerson()}>{messages.people.addFriend}</HubButton></>}/>
      : !data.loading && shown.length===0 && <p className="group-list-empty" data-type="caption">{query ? copy.noMatch : copy.emptyHint}</p>}
    {shown.length>0 && <ul ref={body} className="group-chat-rows" style={virtual ? {position:"relative",height:list.getTotalSize()} : undefined}>{(virtual ? list.getVirtualItems().map(item=>({row:shown[item.index],item})) : shown.map(row=>({row,item:null}))).map(({row,item})=> {
      const group=row.key.startsWith("group:"), id=row.key.slice(group ? 6 : 3), pinned=prefs.pinned.includes(row.key), mute=chatMuted(notices,prefs.muted,row.key);
      const info=group ? data.groups.find(g=>g.groupId===id) : null;
      const entries=[{ id:"pin", label:pinned ? copy.unpin : copy.pin, onSelect:()=>toggleChatFlag(accountId,"pinned",row.key) },
        {id:"archive",label:archived ? copy.restore : copy.archive,onSelect:()=>toggleChatFlag(accountId,"archived",row.key)},
        ...chatMuteEntries(accountId,row.key,{...messages.notifications.mute,mute:messages.notifications.mute.muteChat,unmute:messages.notifications.mute.unmuteChat},notices,prefs.muted)];
      const rowLink = (menuProps?: HubContextMenuTargetProps) => <Link {...menuProps} to={chatRoute(row.key)} state={productLocationState(accountId)} className={mobile ? "group-chat-link mobile-list-row" : "group-chat-link"}>
          {info ? <GroupPhoto info={info} size="xl"/> : <HubAvatar seed={id} name={row.name} size="xl" standalone={false}/>}
          <span className="group-row-body mobile-list-copy"><span className="group-row-name mobile-list-name" data-type="nav-item" data-user-text="" dir="auto">{row.name}</span><span className="group-row-preview mobile-list-secondary" data-type="caption" dir="auto">{info?.syncing ? copy.syncing : info?.archived ? copy.deleted : row.preview ?? (group ? copy.emptyHint : "")}</span>
            {!mobile && <span className="group-row-flags">{group && <Users size={12} aria-label={copy.groups}/>} {pinned && <Pin size={12} aria-label={copy.pin}/>} {mute && <BellOff size={12} aria-label={copy.muted}/>} {info?.ongoingCall && <span>{copy.ongoing}</span>}</span>}</span>
          <span className="group-row-meta mobile-list-tail">{mobile && <span className="group-row-flags">{group && <Users size={12} aria-label={copy.groups}/>} {pinned && <Pin size={12} aria-label={copy.pin}/>} {mute && <BellOff size={12} aria-label={copy.muted}/>} {info?.ongoingCall && <span>{copy.ongoing}</span>}</span>}{row.updatedAt !== null && <time dateTime={new Date(row.updatedAt).toISOString()}>{new Intl.DateTimeFormat(localeTag,{hour:"2-digit",minute:"2-digit"}).format(row.updatedAt)}</time>}
            {(row.unread ?? 0)>0 ? <span className="group-unread">{row.unread!>99 ? "99+" : `${new Intl.NumberFormat(localeTag).format(row.unread!)}${row.partial ? "+" : ""}`}</span> : row.partial && <span className="group-unread" data-unknown="" aria-label={copy.partial} />}</span>
        </Link>;
      return <li key={row.key} className="group-chat-row" data-chat-key={row.key} data-index={item?.index} ref={item ? list.measureElement : undefined} style={item ? {position:"absolute",insetInline:0,top:0,transform:`translateY(${item.start-origin}px)`} : undefined}>
        {mobile ? <HubContextMenu label={row.name} items={entries} renderTarget={rowLink} /> : <>{rowLink()}<HubMenu label={copy.info} items={entries} trigger={{kind:"icon",icon:<MoreHorizontal size={18}/>}} /></>}
      </li>;
    })}</ul>}{create && <CreateGroupSheet accountId={accountId} contacts={contacts} onClose={()=>setCreate(false)}/>}
    {mobile && <MobileFriendCodeDialog accountId={accountId} open={codeOpen} onClose={()=>setCodeOpen(false)}/>}
  </section>;
}
