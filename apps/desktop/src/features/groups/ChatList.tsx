import { Archive, BellOff, LayoutGrid, Lock, LockKeyhole, MessageCirclePlus, MoreHorizontal, Pin, Plus, Settings, UserPlus } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Link, useNavigate } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import {
  closeChatLock,
  getChatLockStatus,
  openChatLock,
  openChatLockWithCode,
  setChatLock,
  setChatLockCode,
  setChatLockEntryHidden,
  type ChatLockStatus,
} from "../../bridge/chatLockBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { productLocationState, buildSettingsRoute } from "../../app/router/routeDescriptors";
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
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { isChatLockSubmit } from "../chatLock/chatLockKeyboard";
import { chatLockStore, useChatLockState } from "../chatLock/chatLockStore";
import { purgeChatLockTraces } from "../chatLock/chatLockPurge";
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
import { useNarrowPhone } from "../../mobile/useNarrowPhone";
import { MobileFriendCodeDialog } from "../../mobile/MobileFriendCode";
import "./groups.css";
import { accountStorage } from "../../shared/storage/scopedStorage";

/**
 * The one Chats list (0.0.1 test #114, Discord-like): friends and groups in one list, pinned first,
 * then the newest, under one header -- the archive toggle and "+" -- and one search. A friend and a
 * group are the same two-line row: the avatar (a group's photo or its member stack), the name with
 * the time, then a status or preview line with the row's marks. The archive toggle swaps the list in
 * the same box with a short fade. The Messages drawer and the phone's Chats tab both show it.
 *
 * #173 adds the Locked chats toggle beside Archive and a Locked view in the same box: the session
 * opens only through the host gate (a platform prompt or the app password), and with a secret code
 * set the search's Enter opens it too. Locked rows leave this list while the view is closed.
 */
type GateRequest = { kind: "open" } | { kind: "lock"; row: ChatRow };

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
  const chatLock = useChatLockState(), lockCopy = messages.chatLock, session = chatLock.session;
  const lockedKeys = useMemo(
    () => new Set<ChatKey>((chatLock.status?.locked ?? []).map(key => key as ChatKey)),
    [chatLock.status?.locked],
  );
  const lockedView = chatLock.lockedView;
  const setLockedView = chatLockStore.getState().setLockedView;
  const [gate, setGate] = useState<GateRequest | null>(null);
  const [password, setPassword] = useState(""), [gateError, setGateError] = useState<string | null>(null), [gateBusy, setGateBusy] = useState(false);
  const gateBusyRef = useRef(false);
  const [noMethod, setNoMethod] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  // The platform can gain or lose its prompt while the app runs (Windows Hello enrolment); the
  // settings page asks the host to look again.
  const openLockSettings = () => {
    setSettingsOpen(true);
    void getChatLockStatus(true).then(
      status => chatLockStore.getState().applyStatus(status),
      () => undefined,
    );
  };
  const [codeDialog, setCodeDialog] = useState(false), [code, setCode] = useState(""), [codeRepeat, setCodeRepeat] = useState(""), [codeError, setCodeError] = useState<string | null>(null);
  const confirm = useConfirm();
  const lockReason = lockCopy.nativeReason;
  useEffect(() => {
    if (chatLock.status !== null && !chatLock.status.sessionOpen) setLockedView(false);
  }, [chatLock.status, setLockedView]);
  const hits = useGroupSearch(accountId, data.groups, query);
  const archivedRows = archivedChats(rows, prefs);
  // Unarchiving or deleting the last archived chat leaves the archive for the main list.
  if (archived && !lockedView && archivedRows.length === 0) setArchived(false);
  // Before the first status arrives the rows could still flash: draw none of them.
  const shown = useMemo(() => chatLock.status === null ? [] : orderedChats(
    (lockedView ? rows.filter(row => lockedKeys.has(row.key)) : rows)
      .map(row => row.key.startsWith("group:") && hits[row.key.slice(6)]
        ? { ...row, preview: hits[row.key.slice(6)] } : row),
    prefs, query, lockedView ? false : archived,
    { lockedOnly: lockedView, lockedKeys },
  ), [rows, prefs, query, archived, hits, lockedView, lockedKeys, chatLock.status]);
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

  function showGateFailure(error: unknown, request: GateRequest) {
    const code = commandErrorCode(error);
    if (code === "chat_lock_cancelled") {
      setGate(request);
      setGateError(null);
      return;
    }
    if (code === "chat_lock_unavailable") {
      setGate(null);
      setNoMethod(true);
      return;
    }
    const message = commandErrorMessage(locale, code);
    if (request.kind === "open" || gate !== null) {
      setGate(request);
      setGateError(message);
    } else {
      toast.show({ tone: "danger", title: lockCopy.gateTitle, description: message });
    }
  }

  async function runGate(request: GateRequest, usePassword: boolean) {
    if (gateBusyRef.current) return;
    gateBusyRef.current = true;
    setGateBusy(true);
    setGateError(null);
    try {
      if (request.kind === "open") {
        const opened = await openChatLock({ reason: lockReason, usePassword }, password === "" ? null : password);
        chatLockStore.getState().applySession(opened);
        setLockedView(true);
        setGate(null);
        setPassword("");
      } else {
        const status = await setChatLock(request.row.key, true, { reason: lockReason, usePassword }, password === "" ? null : password);
        chatLockStore.getState().applyStatus(status);
        purgeChatLockTraces(accountId, new Set([request.row.key]));
        setLockedView(false);
        setGate(null);
        setPassword("");
        toast.show({ tone: "positive", title: lockCopy.toastLocked });
      }
    } catch (error) {
      showGateFailure(error, request);
    } finally {
      gateBusyRef.current = false;
      setGateBusy(false);
    }
  }

  async function closeLockedChats() {
    setSettingsOpen(false);
    try {
      const status = await closeChatLock();
      chatLockStore.getState().applyStatus(status);
    } catch { /* the next status read closes the view too */ }
    setLockedView(false);
  }

  async function lockChat(row: ChatRow) {
    const explained = (() => { try { return accountStorage.getItem(`hub.chat-lock.explained.v1:${accountId}`) === "1"; } catch { return false; } })();
    if (!explained) {
      const answer = await confirm({ title: lockCopy.firstLockTitle, description: lockCopy.firstLockText, confirmLabel: lockCopy.firstLockAction });
      if (answer.status !== "confirmed") return;
      try { accountStorage.setItem(`hub.chat-lock.explained.v1:${accountId}`, "1"); } catch { /* the one-time note may show again */ }
    }
    await runGate({ kind: "lock", row }, false);
  }

  async function unlockChat(row: ChatRow) {
    const answer = await confirm({ title: lockCopy.unlockTitle, description: lockCopy.unlockText, confirmLabel: lockCopy.unlockAction });
    if (answer.status !== "confirmed") return;
    try {
      const status = await setChatLock(row.key, false, { reason: lockReason, usePassword: true });
      chatLockStore.getState().applyStatus(status);
      const session = chatLockStore.getState().session;
      if (session !== null) {
        chatLockStore.getState().applySession({
          ...session, status, chats: status.locked,
        });
      }
      toast.show({ tone: "positive", title: lockCopy.toastUnlocked });
    } catch (error) {
      toast.show({ tone: "danger", title: lockCopy.viewTitle, description: commandErrorMessage(locale, commandErrorCode(error)) });
    }
  }

  async function submitLockedSearch(value: string) {
    if (lockedView || chatLock.status?.codeSet !== true || value.trim() === "") return;
    try {
      const opened = await openChatLockWithCode(value);
      chatLockStore.getState().applySession(opened);
      setLockedView(true);
      setQuery("");
    } catch { /* a miss changes nothing */ }
  }

  async function saveCode() {
    const normalised = code.normalize("NFC").trim();
    const repeated = codeRepeat.normalize("NFC").trim();
    if (Array.from(normalised).length < 4) { setCodeError(lockCopy.codeTooShort); return; }
    if (normalised !== repeated) { setCodeError(lockCopy.codeMismatch); return; }
    setGateBusy(true);
    try {
      const opened = await setChatLockCode(normalised);
      chatLockStore.getState().applySession(opened);
      setCodeDialog(false);
      setCode(""); setCodeRepeat(""); setCodeError(null);
    } catch (error) {
      setCodeError(commandErrorMessage(locale, commandErrorCode(error)));
    } finally {
      setGateBusy(false);
    }
  }

  async function removeCode() {
    const answer = await confirm({ title: lockCopy.settingCode, description: lockCopy.codeRemoveAsk, confirmLabel: lockCopy.codeRemove });
    if (answer.status !== "confirmed") return;
    try {
      const opened = await setChatLockCode(null);
      chatLockStore.getState().applySession(opened);
    } catch (error) {
      toast.show({ tone: "danger", title: lockCopy.settingCode, description: commandErrorMessage(locale, commandErrorCode(error)) });
    }
  }

  async function toggleEntryHidden(hidden: boolean) {
    try {
      const opened = await setChatLockEntryHidden(hidden);
      chatLockStore.getState().applySession(opened);
    } catch (error) {
      toast.show({ tone: "danger", title: lockCopy.settingHide, description: commandErrorMessage(locale, commandErrorCode(error)) });
    }
  }

  const startChat = () => void navigate("/people", { state: productLocationState(accountId) });
  // On a very narrow phone the least important tool (Archived) moves into the "+" menu instead of the bar wrapping.
  const narrowPhone = useNarrowPhone();
  const archivedInMenu = tabBar && narrowPhone && archivedRows.length > 0;
  const lockInMenu = tabBar && narrowPhone && !lockedView && chatLock.status?.entryVisible === true;
  const newItems = [
    ...(lockInMenu ? [{ id: "locked", label: lockCopy.viewTitle, icon: <Lock size={22} aria-hidden="true" />, onSelect: () => void runGate({ kind: "open" }, false) }] : []),
    ...(archivedInMenu ? [{ id: "archived", label: copy.archived, onSelect: () => setArchived(!archived) }] : []),
    { id: "direct", label: copy.newChat, onSelect: startChat }, { id: "group", label: copy.create, onSelect: () => setCreate(true) },
    { id: "person", label: messages.people.addFriend, onSelect: () => addPerson() },
    ...(mobile ? [{ id: "code", label: messages.shortCodes.friendCodeTitle, onSelect: () => setCodeOpen(true) }] : [])];
  const time = new Intl.DateTimeFormat(localeTag, { hour: "2-digit", minute: "2-digit" }), count = new Intl.NumberFormat(localeTag);
  // No chat at all is the start of one (0.0.1 mobile m8), never a faint caption.
  const firstChat = chatLock.status !== null && !lockedView && !archived && !data.loading && query === "" && shown.length === 0;
  const iconSize = tabBar ? 24 : 16;
  const lockUnread = rows.filter(row => lockedKeys.has(row.key)).reduce((count, row) => count + (row.unread ?? 0), 0);
  const lockBadgeCount = Math.max(lockUnread, chatLock.status?.entryUnread ?? 0);
  const lockBadge = chatLock.status?.entryVisible === true && lockBadgeCount > 0
    ? <HubBadge kind="count" tone="accent" emphasis="solid" value={lockBadgeCount > 99 ? "99+" : count.format(lockBadgeCount)} />
    : undefined;
  const lockToggle = !lockedView && !lockInMenu && chatLock.status?.entryVisible === true && <HubIconButton size="md"
    data-chat-lock-toggle="" label={lockCopy.viewTitle} pressed={lockedView} icon={<Lock aria-hidden="true" size={iconSize} />} badge={lockBadge}
    onClick={() => void runGate({ kind: "open" }, false)} />;
  const actions = lockedView ? <>
    <HubIconButton size={tabBar ? "md" : "sm"} data-chat-lock-close="" label={lockCopy.viewLock} icon={<Lock aria-hidden="true" size={iconSize} />}
      onClick={() => void closeLockedChats()} />
    <HubIconButton size={tabBar ? "md" : "sm"} data-chat-lock-settings="" label={lockCopy.settingsTitle} icon={<Settings aria-hidden="true" size={iconSize} />}
      onClick={openLockSettings} />
  </> : <>
    {lockToggle}
    {archivedRows.length > 0 && !archivedInMenu && <HubIconButton size="md" label={copy.archived} pressed={archived}
      icon={<Archive aria-hidden="true" size={iconSize} />} onClick={() => setArchived(!archived)}
      badge={!archived && archivedBadge !== null ? <HubBadge kind="count" tone="neutral" value={archivedBadge} /> : undefined} />}
    <HubMenu label={copy.newChat} trigger={{ kind: "icon", icon: <Plus aria-hidden="true" size={iconSize} />, size: tabBar ? "md" : "sm" }} items={newItems} />
  </>;
  const title = <h2 id="chat-list-title" data-type="section-label" className="chat-list-title">{lockedView ? lockCopy.viewTitle : archived ? copy.archived : copy.chats}</h2>;

  function openPerson(event: MouseEvent<HTMLAnchorElement>, peerAccountId: string) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const avatar = event.currentTarget.querySelector<HTMLElement>("[data-part='icon']");
    peerTravel({ peerAccountId, origin: (avatar ?? event.currentTarget).getBoundingClientRect(), keyboard: event.detail === 0 });
  }

  function entriesOf(row: ChatRow, pinned: boolean): HubMenuEntry[] {
    const peer = row.key.startsWith("dm:") ? row.key.slice(3) : null;
    const locked = lockedView || lockedKeys.has(row.key);
    const lockEntry: HubMenuEntry = locked
      ? { id: "unlock", label: lockCopy.menuUnlock, icon: <LockKeyhole size={16} aria-hidden="true" />,
        onSelect: () => unlockChat(row) }
      : { id: "lock", label: lockCopy.menuLock, description: lockCopy.lockTip,
        icon: <Lock size={16} aria-hidden="true" />, onSelect: () => lockChat(row) };
    return [{ id: "pin", label: pinned ? copy.unpin : copy.pin, onSelect: () => toggleChatFlag(accountId, "pinned", row.key) },
      ...(lockedView ? [] : [{ id: "archive", label: archived ? copy.restore : copy.archive, onSelect: () => toggleChatFlag(accountId, "archived", row.key) }]),
      lockEntry,
      ...(peer !== null && !mobile && !lockedView ? [{ id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />,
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
      {(lockedView || lockedKeys.has(row.key)) && <Lock size={12} aria-label={lockCopy.lockedRow} />}
      {pinned && <Pin size={12} aria-label={copy.pin} />}
      {mute && <BellOff size={12} aria-label={copy.muted} />}
    </>;
    const hasFlags = pinned || mute || lockedView || lockedKeys.has(row.key), hasMeta = hasFlags || row.updatedAt !== null;
    // A count marks what is unread; a lone dot for "maybe more, not yet counted" read as a second
    // presence light beside the avatar's, so a row with nothing counted shows nothing.
    const badge = unread > 0 ? <HubBadge kind="count" tone={mute ? "neutral" : "accent"} emphasis="solid"
      value={unread > 99 ? "99+" : `${count.format(unread)}${row.partial ? "+" : ""}`} />
      : null;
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
  const search = {
    label: lockedView ? lockCopy.search : copy.search,
    clearLabel: copy.close, value: query, onValueChange: setQuery,
    ...(!lockedView && chatLock.status?.codeSet === true
      ? { onSubmit: (value: string) => void submitLockedSearch(value), submitMode: "enter" as const }
      : {}),
  };
  return <div ref={root} data-scope={mobile ? undefined : "messages-nav"} data-part={mobile ? undefined : "root"}
    className={mobile ? "group-chat-list" : "hub-has-scope hub-scope-messages-nav hub-has-part hub-part-root"}>
    {tabBar ? <MobileTabHeader tab="messages" search={search} action={actions} />
      : <>
        <div className="group-list-toolbar">{title}{actions}</div>
        <HubSearchField {...search} placeholder={search.label} />
      </>}
    {data.errorCode && <p role="alert" className="group-list-empty" data-type="caption">{copy.failed}</p>}
    <section key={lockedView ? "locked" : archived ? "archived" : "chats"} className="chat-list-view" aria-labelledby={tabBar ? undefined : "chat-list-title"}
      aria-label={tabBar ? (lockedView ? lockCopy.viewTitle : archived ? copy.archived : copy.chats) : undefined}>
      {tabBar && (lockedView || archived) && <div className="group-list-toolbar">{title}</div>}
      {firstChat ? <HubEmptyState className="group-chat-empty" kind="no-messages-dm" size={tabBar ? "page" : "panel"} title={copy.emptyTitle} description={copy.emptyLine}
        actions={<><HubButton variant="primary" icon={<MessageCirclePlus aria-hidden="true" size={16} />} onClick={startChat}>{copy.startChat}</HubButton>
          <HubButton variant="secondary" icon={<UserPlus aria-hidden="true" size={16} />} onClick={() => addPerson()}>{messages.people.addFriend}</HubButton></>} />
        : lockedView && shown.length === 0 ? <p className="group-list-empty" data-type="caption">{query === "" ? lockCopy.empty : lockCopy.noMatch}</p>
        : chatLock.status !== null && !data.loading && shown.length === 0 && <p className="group-list-empty" data-type="caption">{copy.noMatch}</p>}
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
    <HubStatusDialog open={gate !== null} onClose={() => { setGate(null); setPassword(""); setGateError(null); }}
      title={lockCopy.gateTitle} closeLabel={lockCopy.close} busy={gateBusy}
      step={<>
        <p>{lockCopy.passwordLine}</p>
        <HubField label={lockCopy.passwordLabel} error={gateError} messageLines={2}>
          <HubSecretField value={password} revealLabel={lockCopy.passwordShow} autoComplete="current-password" autoFocus
            onChange={(event) => setPassword(event.target.value)}
            onKeyDown={(event) => {
              if (gate === null || !isChatLockSubmit(event.nativeEvent, gateBusyRef.current)) return;
              event.preventDefault();
              void runGate(gate, true);
            }} />
        </HubField>
      </>}
      footer={<HubButton variant="primary" disabled={gateBusy} state={Boolean(gateBusy) ? "busy" : "idle"} onClick={() => gate !== null && void runGate(gate, true)}>{lockCopy.passwordAction}</HubButton>} />
    <HubStatusDialog open={noMethod} onClose={() => setNoMethod(false)} title={lockCopy.noMethodTitle}
      closeLabel={lockCopy.close} step={<p>{lockCopy.noMethodText}</p>}
      footer={<HubButton variant="primary" onClick={() => {
        setNoMethod(false);
        void navigate(buildSettingsRoute("privacy"), { state: productLocationState(accountId) });
      }}>{lockCopy.noMethodAction}</HubButton>} />
    <HubStatusDialog open={settingsOpen} onClose={() => setSettingsOpen(false)} title={lockCopy.settingsTitle}
      closeLabel={lockCopy.settingsClose} step="" result={
        <div className="chat-lock-settings">
          <div className="chat-lock-setting-row">
            <span className="chat-lock-setting-copy">{lockCopy.settingCode}
              <HubInfoTip label={lockCopy.settingCode}>{lockCopy.codeTip}</HubInfoTip></span>
            <span className="chat-lock-setting-control">
              {chatLock.status?.codeSet === true ? <>
                <HubButton size="sm" variant="ghost" onClick={() => { setCode(""); setCodeRepeat(""); setCodeError(null); setCodeDialog(true); }}>{lockCopy.codeChange}</HubButton>
                <HubButton size="sm" variant="ghost" data-tone="danger" onClick={() => void removeCode()}>{lockCopy.codeRemove}</HubButton>
              </> : <HubButton size="sm" variant="secondary" onClick={() => { setCode(""); setCodeRepeat(""); setCodeError(null); setCodeDialog(true); }}>{lockCopy.codeSet}</HubButton>}
            </span>
          </div>
          <div className="chat-lock-setting-row">
            <span className="chat-lock-setting-copy">{lockCopy.settingHide}
              <HubInfoTip label={lockCopy.settingHide}>{lockCopy.hideTip}</HubInfoTip></span>
            <HubSwitch label={<span className="hub-visually-hidden">{lockCopy.settingHide}</span>} checked={session?.entryHidden === true}
              disabled={chatLock.status?.codeSet !== true} onCheckedChange={(hidden) => void toggleEntryHidden(hidden)} />
          </div>
        </div>
      }
      footer={<HubButton onClick={() => setSettingsOpen(false)}>{lockCopy.settingsDone}</HubButton>} />
    <HubStatusDialog open={codeDialog} onClose={() => { setCodeDialog(false); setCode(""); setCodeRepeat(""); setCodeError(null); }}
      title={lockCopy.settingCode} closeLabel={lockCopy.close} busy={gateBusy} step={<>
        <HubField label={lockCopy.codeField} error={codeError} messageLines={2}>
          <HubSecretField value={code} revealLabel={lockCopy.passwordShow} autoComplete="new-password" autoFocus
            onChange={(event) => { setCode(event.target.value); setCodeError(null); }} />
        </HubField>
        <HubField label={lockCopy.codeRepeat}>
          <HubSecretField value={codeRepeat} revealLabel={lockCopy.passwordShow} autoComplete="new-password"
            onChange={(event) => { setCodeRepeat(event.target.value); setCodeError(null); }} />
        </HubField>
      </>} footer={<HubButton variant="primary" state={Boolean(gateBusy) ? "busy" : "idle"} onClick={() => void saveCode()}>{lockCopy.codeSave}</HubButton>} />
  </div>;
}
