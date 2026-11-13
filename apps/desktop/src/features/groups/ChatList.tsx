import { Archive, BellOff, LayoutGrid, MessageCirclePlus, MoreHorizontal, Pin, Plus, UserPlus } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Link, useNavigate } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { productLocationState } from "../../app/router/routeDescriptors";
import { usePeerTravel } from "../../app/shell/spaceTravel";
import { useI18n } from "../../i18n/I18nProvider";
import { chatMuteEntries, chatMuted } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubMenu, HubContextMenu, type HubContextMenuTargetProps, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { useGroupSearch } from "./useGroupSearch";
import { useChatRows } from "./useChatRows";
import { useDmSummaryVisibility } from "../messages/useDmSummaries";
import { orderedChats, chatRoute, badgeLabel, archivedChats, type ChatKey, type ChatRow } from "./chatModel";
import { useChatPreferences, toggleChatFlag } from "./chatPreferences";
import { useGroups } from "./groupData";
import { useGroupsCopy } from "./groupsCopy";
import { GroupAvatar } from "./GroupAvatar";
import { useMemberNamer } from "./groupMembers";
import { CreateGroupSheet } from "./CreateGroupSheet";
import { useAddPerson } from "../people/useAddPerson";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { openWorkspaceLabel, openWorkspaceSource } from "../workspaces/openWorkspaceSource";
import { MobileTabHeader, useMobileTab } from "../../mobile/MobileTabHeader";
import { MobileFriendCodeDialog } from "../../mobile/MobileFriendCode";
import "./groups.css";

/**
 * The one Chats list (0.0.1 test #114, Discord-like): friends and groups in one list, pinned first,
 * then the newest, under one header -- the archive toggle and "+" -- and one search. A friend and a
 * group are the same two-line row: the avatar (a group's photo or its member stack), the name with
 * the time, then a status or preview line with the row's marks. The archive toggle swaps the list in
 * the same box with a short fade. The Messages drawer and the phone's Chats tab both show it.
 */
export function ChatList({ accountId, contacts, active = null }: {
  accountId: string; contacts: readonly ContactSnapshot[]; active?: ChatKey | null;
}) {
  const navigate = useNavigate(), peerTravel = usePeerTravel();
  const mobile = isMobileRuntime();
  const copy = useGroupsCopy(), { locale, localeTag, messages } = useI18n();
  const addPerson = useAddPerson(accountId);
  const presenceOf = usePersonPresenceLookup(accountId);
  const ownName = useCanonicalStore(state => state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.profile?.displayName ?? null : null);
  const memberName = useMemberNamer(), local = useMemo(() => ({ accountId, name: ownName }), [accountId, ownName]);
  // The phone's Chats tab puts the search and the header actions in the shared tab bar; elsewhere the list keeps its own.
  const tabBar = useMobileTab() === "messages";
  const notices = useNotificationPreferences(state => state.preferences);
  const prefs = useChatPreferences(accountId), data = useGroups(accountId), rows = useChatRows(accountId, contacts);
  const [query, setQuery] = useState(""), [archived, setArchived] = useState(false), [create, setCreate] = useState(false), [codeOpen, setCodeOpen] = useState(false);
  const hits = useGroupSearch(accountId, data.groups, query);
  const archivedRows = archivedChats(rows, prefs);
  // Unarchiving or deleting the last archived chat leaves the archive for the main list.
  if (archived && archivedRows.length === 0) setArchived(false);
  const shown = useMemo(() => orderedChats(rows.map(row => row.key.startsWith("group:") && hits[row.key.slice(6)]
    ? { ...row, preview: hits[row.key.slice(6)] } : row), prefs, query, archived), [rows, prefs, query, archived, hits]);
  const root = useRef<HTMLDivElement>(null), body = useRef<HTMLUListElement>(null), scroll = useRef<HTMLElement | null>(null);
  const [origin, setOrigin] = useState(0), [, rebind] = useState(0);
  const virtual = shown.length > 60;
  const list = useVirtualizer({ enabled: virtual, count: shown.length, getScrollElement: () => scroll.current, getItemKey: i => shown[i].key,
    estimateSize: () => 72, overscan: 6, scrollMargin: origin, initialRect: { width: 360, height: 640 } });
  useDmSummaryVisibility(accountId, (virtual ? list.getVirtualItems().map(item => shown[item.index]!) : shown)
    .filter(row => row.key.startsWith("dm:")).map(row => row.key.slice(3)));
  useEffect(() => {
    if (!virtual || !body.current) return;
    const owner = root.current?.closest<HTMLElement>(".mobile-main-list,.mobile-nav-body,.hub-scope-shell.hub-part-nav-content");
    if (!owner) return;
    scroll.current = owner; rebind(n => n + 1);
    const measure = () => { if (body.current) setOrigin(body.current.getBoundingClientRect().top - owner.getBoundingClientRect().top + owner.scrollTop); };
    measure();
    const observer = new ResizeObserver(measure); observer.observe(owner);
    return () => { observer.disconnect(); scroll.current = null; };
  }, [virtual, archived]);
  const archivedBadge = badgeLabel({ count: archivedRows.reduce((n, r) => n + (r.unread ?? 0), 0),
    partial: archivedRows.some(r => r.partial || r.unread === null) }, localeTag);
  const startChat = () => void navigate("/people", { state: productLocationState(accountId) });
  const newItems = [{ id: "direct", label: copy.newChat, onSelect: startChat }, { id: "group", label: copy.create, onSelect: () => setCreate(true) },
    { id: "person", label: messages.people.addFriend, onSelect: () => addPerson() },
    ...(mobile ? [{ id: "code", label: messages.shortCodes.friendCodeTitle, onSelect: () => setCodeOpen(true) }] : [])];
  const time = new Intl.DateTimeFormat(localeTag, { hour: "2-digit", minute: "2-digit" }), count = new Intl.NumberFormat(localeTag);
  // No chat at all is the start of one (0.0.1 mobile m8), never a faint caption.
  const firstChat = !archived && !data.loading && query === "" && shown.length === 0;
  const iconSize = tabBar ? 24 : 16;
  const actions = <>
    {archivedRows.length > 0 && <HubIconButton size={tabBar ? "default" : "compact"} label={copy.archived} pressed={archived}
      icon={<Archive aria-hidden="true" size={iconSize} />} onClick={() => setArchived(!archived)}
      badge={!archived && archivedBadge !== null ? <HubBadge kind="count" tone="neutral" value={archivedBadge} /> : undefined} />}
    <HubMenu label={copy.newChat} trigger={{ kind: "icon", icon: <Plus aria-hidden="true" size={iconSize} />, size: tabBar ? "default" : "compact" }} items={newItems} />
  </>;
  const title = <h2 id="chat-list-title" data-type="section-label" className="chat-list-title">{archived ? copy.archived : copy.chats}</h2>;

  function openPerson(event: MouseEvent<HTMLAnchorElement>, peerAccountId: string) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const avatar = event.currentTarget.querySelector<HTMLElement>("[data-part='icon']");
    peerTravel({ peerAccountId, origin: (avatar ?? event.currentTarget).getBoundingClientRect(), keyboard: event.detail === 0 });
  }

  function entriesOf(row: ChatRow, pinned: boolean): HubMenuEntry[] {
    const peer = row.key.startsWith("dm:") ? row.key.slice(3) : null;
    return [{ id: "pin", label: pinned ? copy.unpin : copy.pin, onSelect: () => toggleChatFlag(accountId, "pinned", row.key) },
      { id: "archive", label: archived ? copy.restore : copy.archive, onSelect: () => toggleChatFlag(accountId, "archived", row.key) },
      ...(peer !== null && !mobile ? [{ id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />,
        onSelect: () => { openWorkspaceSource({ accountId, source: { kind: "dm", peerId: peer }, title: row.name, locale, navigate }); } }] : []),
      ...chatMuteEntries(accountId, row.key, { ...messages.notifications.mute, mute: messages.notifications.mute.muteChat,
        unmute: messages.notifications.mute.unmuteChat }, notices, prefs.muted)];
  }

  function renderRow(row: ChatRow) {
    const group = row.key.startsWith("group:"), id = row.key.slice(group ? 6 : 3), pinned = prefs.pinned.includes(row.key);
    const mute = chatMuted(notices, prefs.muted, row.key), info = group ? data.groups.find(g => g.groupId === id) : undefined;
    const presence = group ? null : presenceOf(id);
    const current = row.key === active, unread = row.unread ?? 0, entries = entriesOf(row, pinned);
    // A group says what it is doing before its newest message; a friend shows their status on the
    // computer and the newest message on the phone, as each list did before.
    const second = info?.syncing ? copy.syncing : info?.archived ? copy.deleted : info?.ongoingCall ? copy.ongoing
      : group || mobile ? row.preview : presence?.label ?? null;
    const avatar = info ? <GroupAvatar info={info} name={row.name} local={local} nameOf={memberName} size={mobile ? "xl" : "lg"} />
      : <HubAvatar seed={id} name={row.name} size={mobile ? "xl" : "lg"} standalone={false} presence={presence?.dot ?? null} />;
    const flags = <>
      {pinned && <Pin size={12} aria-label={copy.pin} />}
      {mute && <BellOff size={12} aria-label={copy.muted} />}
    </>;
    const hasFlags = pinned || mute, hasMeta = hasFlags || row.updatedAt !== null;
    const badge = unread > 0 ? <HubBadge kind="count" tone={mute ? "neutral" : "accent"} emphasis="solid"
      value={unread > 99 ? "99+" : `${count.format(unread)}${row.partial ? "+" : ""}`} />
      : row.partial ? <HubBadge kind="dot" tone="neutral" /> : null;
    const stamp = row.updatedAt !== null && <time dateTime={new Date(row.updatedAt).toISOString()}>{time.format(row.updatedAt)}</time>;
    if (mobile) return <HubContextMenu label={row.name} items={entries} renderTarget={(target: HubContextMenuTargetProps) =>
      <Link {...target} to={chatRoute(row.key)} state={productLocationState(accountId)} className="group-chat-link mobile-list-row">
        {avatar}
        <span className="mobile-list-copy">
          <span className="mobile-list-name-line">
            <span className="mobile-list-name" data-user-text="" dir="auto">{row.name}</span>
            {hasMeta && <span className="group-row-meta">{flags}{stamp}</span>}
          </span>
          {(second || badge) && <span className="mobile-list-status-line">
            <span className="mobile-list-secondary" dir="auto">{second}</span>
            {badge && <span className="group-row-badge">{badge}</span>}
          </span>}
        </span>
      </Link>} />;
    return <>
      <HubContextMenu label={row.name} items={entries} renderTarget={target => <Link {...target} to={chatRoute(row.key)}
        state={productLocationState(accountId)} aria-current={current ? "page" : undefined} data-scope="nav-item" data-part="root"
        data-selected={current ? "" : undefined} data-row="chat" onClick={group ? undefined : event => openPerson(event, id)}
        className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root">
        <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">{avatar}</span>
        <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
          <span className="chat-row-line">
            <span data-scope="messages-nav" data-part="name" data-user-text="" dir="auto"
              className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-name">{row.name}</span>
            {hasFlags && <span className="chat-row-marks">{flags}</span>}
            <span className="chat-row-time" data-type="meta">{stamp}</span>
          </span>
          <span className="chat-row-line">
            <span data-scope="messages-nav" data-part="status" data-type="caption" dir="auto"
              className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-status">{second}</span>
            <span className="chat-row-badge">{badge}</span>
          </span>
        </span>
      </Link>} />
      <span className="chat-row-more">
        <HubMenu label={messages.messages.conversationActions(row.name)} items={entries} trigger={{ kind: "icon", icon: <MoreHorizontal size={16} aria-hidden="true" /> }} />
      </span>
    </>;
  }

  const items = virtual ? list.getVirtualItems().map(item => ({ row: shown[item.index]!, item })) : shown.map(row => ({ row, item: null }));
  return <div ref={root} data-scope={mobile ? undefined : "messages-nav"} data-part={mobile ? undefined : "root"}
    className={mobile ? "group-chat-list" : "hub-has-scope hub-scope-messages-nav hub-has-part hub-part-root"}>
    {tabBar ? <MobileTabHeader tab="messages" search={{ label: copy.search, clearLabel: copy.close, value: query, onValueChange: setQuery }} action={actions} />
      : <>
        <div className="group-list-toolbar">{title}{actions}</div>
        <HubSearchField label={copy.search} placeholder={copy.search} clearLabel={copy.close} value={query} onValueChange={setQuery} />
      </>}
    {data.errorCode && <p role="alert" className="group-list-empty" data-type="caption">{copy.failed}</p>}
    <section key={archived ? "archived" : "chats"} className="chat-list-view" aria-labelledby={tabBar ? undefined : "chat-list-title"}
      aria-label={tabBar ? (archived ? copy.archived : copy.chats) : undefined}>
      {tabBar && archived && <div className="group-list-toolbar">{title}</div>}
      {firstChat ? <HubEmptyState className="group-chat-empty" kind="no-messages-dm" size={tabBar ? "page" : "panel"} title={copy.emptyTitle} description={copy.emptyLine}
        actions={<><HubButton variant="primary" icon={<MessageCirclePlus aria-hidden="true" size={16} />} onClick={startChat}>{copy.startChat}</HubButton>
          <HubButton variant="secondary" icon={<UserPlus aria-hidden="true" size={16} />} onClick={() => addPerson()}>{messages.people.addFriend}</HubButton></>} />
        : !data.loading && shown.length === 0 && <p className="group-list-empty" data-type="caption">{copy.noMatch}</p>}
      {shown.length > 0 && <ul ref={body} className={mobile ? "group-chat-rows" : "group-chat-rows hub-has-scope hub-scope-messages-nav hub-has-part hub-part-list"}
        data-scope={mobile ? undefined : "messages-nav"} data-part={mobile ? undefined : "list"} style={virtual ? { position: "relative", height: list.getTotalSize() } : undefined}>
        {items.map(({ row, item }) => <li key={row.key} className="group-chat-row" data-chat-key={row.key} data-index={item?.index}
          ref={item ? list.measureElement : undefined}
          style={item ? { position: "absolute", insetInline: 0, top: 0, transform: `translateY(${item.start - origin}px)` } : undefined}>
          {renderRow(row)}
        </li>)}
      </ul>}
    </section>
    {create && <CreateGroupSheet accountId={accountId} contacts={contacts} onClose={() => setCreate(false)} />}
    {mobile && <MobileFriendCodeDialog accountId={accountId} open={codeOpen} onClose={() => setCodeOpen(false)} />}
  </div>;
}
