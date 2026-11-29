import { useEffect, useRef, useState, type ReactNode } from "react";
import { useNavigate } from "react-router";
import {
  Bell, Bot, ChevronRight, Link2, LogOut, MoreHorizontal, Settings, Trash2, UserPlus, UserRoundCheck,
} from "lucide-react";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { groupAction, groupApprovals, type GroupApproval, type GroupInfo } from "../../bridge/groupsBridge";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { ContextSlot } from "../../app/shell/RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubTabs } from "../../shared/ui/primitive/HubTabs";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { useCurrentSession } from "../../state/session/currentSession";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { ScopedSharedContent } from "../messages/sharedContent/ScopedSharedContent";
import type { SharedContentKind } from "../messages/sharedContent/sharedContentModel";
import type { ScopedJumpOutcome } from "../scopedSpaces/scopedSearchJump";
import type { ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";
import { personNameOf } from "../scopedSpaces/inviteCandidates";
import { useGroupsCopy } from "./groupsCopy";
import { useGroupLabel } from "./groupMembers";
import { refreshGroups } from "./groupData";
import { GroupPhoto } from "./GroupPhoto";
import { useChatPreferences } from "./chatPreferences";
import { chatMuted, muteChatFor, unmuteChat } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { readOpenGroupInvites } from "./groupInvites";
import { GroupFriendPicker, GroupLinkDialog, GroupRequestsDialog } from "./GroupInviteDialogs";
import { GroupSettingsDialog } from "./GroupSettingsDialog";
import { BotAddDialog } from "../bots/BotAddDialog";

type Tab = "members" | SharedContentKind;
type Modal = "invite" | "link" | "requests" | "settings" | "bot" | null;

/**
 * The group info dialog, after Telegram's (test 0.0.1 #74): a compact header (photo, name, member
 * count), one card of the group's own controls (the invite link, notifications, settings, and the
 * join requests while there are any), then Members, Media, Files and Links as tabs in one fixed
 * size, only the tab's body scrolling. Leaving or deleting sits quietly at the bottom. Every form
 * opens in a small dialog of its own.
 */
export function GroupInfoSheet({ accountId, info, contacts, members, localName, naming, onShow, onClose }: {
  accountId: string;
  info: GroupInfo;
  contacts: readonly ContactSnapshot[];
  members: readonly ScopedSpaceMember[];
  localName: string | null;
  naming: ScopedAuthorNaming;
  /** Shows a shared item's message in the chat (the dialog closes first). */
  onShow(createOperationId: string): Promise<ScopedJumpOutcome>;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const copy = useGroupsCopy(), confirm = useConfirm(), navigate = useNavigate(), groupName = useGroupLabel()(info);
  const presenceOf = usePersonPresenceLookup(accountId);
  const [tab, setTab] = useState<Tab>("members"), [modal, setModal] = useState<Modal>(null);
  const [requests, setRequests] = useState<readonly GroupApproval[]>([]);
  const [invited, setInvited] = useState<ReadonlyMap<string, "invited" | "pending">>(new Map());
  const [error, setError] = useState<string | null>(null);
  const live = useRef(true), prefs = useChatPreferences(accountId);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  const session = useCurrentSession();
  useEffect(() => { if (!session?.current()) onClose(); }, [session?.epoch]);
  const current = () => live.current && session?.accountId === accountId && session.current();
  const admin = info.isOwner || info.isAdmin, mutable = !info.archived && !info.syncing && !info.updateRequired;
  const canInvite = info.canInvite && mutable;
  async function readQueues() {
    const [open, queue] = await Promise.all([
      canInvite ? readOpenGroupInvites(info.groupId).catch(() => new Map()) : new Map(),
      admin && mutable ? groupApprovals(info.groupId).catch(() => []) : [],
    ]);
    if (!current()) return;
    setInvited(open);
    setRequests(queue);
  }
  useEffect(() => { void readQueues(); }, [info.groupId, info.revision, canInvite, admin]);
  async function destructive(title: string, label: string, action: () => Promise<unknown>, detail = groupName) {
    const result = await confirm({ title, description: detail, confirmLabel: label, cancelLabel: copy.cancel,
      tone: "danger", target: { key: `${accountId}:${info.groupId}`, isCurrent: current },
      action: async () => {
        try { await action(); return { ok: true }; } catch { return { ok: false, message: copy.failed }; }
      } });
    if (result.status === "confirmed" && current()) refreshGroups();
  }
  async function run(action: () => Promise<unknown>) {
    setError(null);
    try { await action(); if (current()) refreshGroups(); }
    catch { if (current()) setError(copy.failed); }
  }
  const nameOf = (member: ScopedSpaceMember) => member.isLocal ? localName ?? copy.member
    : contacts.find(c => c.accountId === member.accountId)?.profile?.displayName
      ?? member.displayName ?? copy.member;
  const key = `group:${info.groupId}` as const;
  const muted = chatMuted(useNotificationPreferences(state => state.preferences), prefs.muted, key);
  const mobile = isMobileRuntime();
  const number = new Intl.NumberFormat(localeTag);
  const exit = () => destructive(info.isOwner ? copy.deleteAsk : copy.leaveAsk,
    info.isOwner ? copy.delete : copy.leave, async () => {
      await groupAction(info.groupId, info.isOwner ? "delete" : "leave");
      onClose();
      void navigate("/messages/classic", { state: productLocationState(accountId) });
    });
  const memberIds = new Set(members.map(member => member.accountId));
  const waiting = [...invited].filter(([id]) => !memberIds.has(id));

  const memberRows = <ul className="group-member-list">
    {canInvite && <li>
      <button type="button" className="group-member-add" onClick={() => setModal("invite")}>
        <span className="group-card-icon" aria-hidden="true"><UserPlus size={18} /></span>
        <span>{copy.addMembers}</span>
      </button>
    </li>}
    {members.map(member => {
      const items: HubMenuEntry[] = [];
      if (admin && !member.isOwner && !member.isLocal) {
        items.push({ id: "remove", label: copy.remove, onSelect: () => void destructive(copy.removeAsk,
          copy.remove, () => groupAction(info.groupId, "kick", member.accountId), nameOf(member)) });
        items.push({ id: "ban", label: copy.ban, onSelect: () => void destructive(copy.removeAsk, copy.ban,
          () => groupAction(info.groupId, "ban", member.accountId), nameOf(member)) });
      }
      if (info.isOwner && !member.isLocal) {
        items.push({ id: "admin", label: member.isAdmin ? copy.demote : copy.appoint,
          onSelect: () => void run(() => groupAction(info.groupId,
            member.isAdmin ? "remove_admin" : "appoint_admin", member.accountId)) });
        items.push({ id: "transfer", label: copy.transfer, onSelect: () => void destructive(copy.transferAsk,
          copy.transfer, () => groupAction(info.groupId, "transfer", member.accountId), nameOf(member)) });
      }
      const shown = member.isLocal ? null : presenceOf(member.accountId);
      const role = member.isOwner ? copy.owner : member.isAdmin ? copy.admin : null;
      return <li key={member.accountId}>
        <HubAvatar seed={member.accountId} name={nameOf(member)} size="md" standalone={false}
          presence={shown?.dot} />
        <span className="group-member-copy">
          <span className="group-member-name">
            <span data-user-text="" dir="auto">{nameOf(member)}</span>
          </span>
          {role !== null ? <span className="group-member-role"><HubBadge kind="label" tone="accent" value={role} /></span>
            : <small dir="auto">{member.isLocal ? messages.spaceAdmin.online : shown?.label ?? ""}</small>}
        </span>
        {items.length > 0 && <HubMenu label={copy.memberActions(nameOf(member))} items={items}
          trigger={{ kind: "icon", icon: <MoreHorizontal size={18} /> }} />}
      </li>;
    })}
    {waiting.map(([id, state]) => <li key={id} data-invited="">
      <HubAvatar seed={id} name={personNameOf(contacts, id)} size="md" standalone={false} />
      <span className="group-member-copy">
        <span className="group-member-name">
          <span data-user-text="" dir="auto">{personNameOf(contacts, id)}</span>
        </span>
        <small>{state === "invited" ? copy.invited : copy.pending}</small>
      </span>
    </li>)}
  </ul>;

  const shared = (kind: SharedContentKind) => <ScopedSharedContent group spaceId={info.groupId}
    channelId={info.textChannelId} channelName={groupName} naming={naming} kind={kind}
    signal={info.previewOperationId} onShow={async operation => { onClose(); return onShow(operation); }}
    onBack={onClose} />;
  const text = messages.sharedContent;
  const tabs = <HubTabs label={copy.info} value={tab} closeLabel={() => ""}
    onValueChange={value => setTab(value as Tab)} className="group-info-tabs"
    items={[
      { id: "members", label: copy.members, content: memberRows },
      { id: "media", label: text.media, content: tab === "media" ? shared("media") : null },
      { id: "files", label: text.files, content: tab === "files" ? shared("files") : null },
      { id: "links", label: text.links, content: tab === "links" ? shared("links") : null },
    ]} />;

  const content = <>
    <header className="group-info-identity">
      <GroupPhoto info={info} size="2xl" />
      <div>
        <h2 data-user-text="" dir="auto">{groupName}</h2>
        <p>{copy.memberCount(number.format(info.memberCount))}</p>
        {info.description && <p className="group-info-description" dir="auto">{info.description}</p>}
      </div>
    </header>
    <div className="group-info-card">
      {canInvite && <CardRow id="link" icon={<Link2 size={18} />} label={copy.inviteLink}
        onClick={() => setModal("link")} />}
      {canInvite && <CardRow id="bot" icon={<Bot size={18} />} label={messages.bots.add.title}
        onClick={() => setModal("bot")} />}
      {requests.length > 0 && <CardRow id="requests" icon={<UserRoundCheck size={18} />} label={copy.approvals}
        end={<HubBadge kind="count" tone="accent" emphasis="solid" value={number.format(requests.length)} />}
        onClick={() => setModal("requests")} />}
      <div className="group-card-row">
        <span className="group-card-icon" aria-hidden="true"><Bell size={18} /></span>
        <HubSwitch checked={!muted} label={copy.notifications} onCheckedChange={() => {
          if (muted) unmuteChat(accountId, key);
          else muteChatFor(accountId, key, "forever");
        }} />
      </div>
      {(info.canEditInfo || admin) && mutable && <CardRow id="settings" icon={<Settings size={18} />}
        label={copy.settings} onClick={() => setModal("settings")} />}
    </div>
    {tabs}
  </>;
  const danger = <HubButton variant="ghost" size="sm" className="group-danger-button"
    icon={info.isOwner ? <Trash2 size={16} aria-hidden="true" /> : <LogOut size={16} aria-hidden="true" />}
    onClick={() => void exit()}>{info.isOwner ? copy.delete : copy.leave}</HubButton>;
  const modals = <>
    {modal === "invite" && <GroupFriendPicker info={info} contacts={contacts} memberIds={memberIds}
      invited={invited} isCurrent={current} onSent={() => { refreshGroups(); void readQueues(); }}
      onClose={() => setModal(null)} />}
    {modal === "link" && <GroupLinkDialog info={info} admin={admin} isCurrent={current}
      onClose={() => setModal(null)} />}
    {modal === "requests" && <GroupRequestsDialog info={info} requests={requests} contacts={contacts}
      isCurrent={current} onDone={() => { refreshGroups(); void readQueues(); }}
      onClose={() => setModal(null)} />}
    {modal === "settings" && <GroupSettingsDialog accountId={accountId} info={info} admin={admin}
      isCurrent={current} onClose={() => setModal(null)} />}
    {modal === "bot" && <BotAddDialog spaceId={info.groupId} spaceName={groupName}
      onClose={() => setModal(null)} onAdded={() => refreshGroups()} />}
  </>;
  if (mobile) return <ContextSlot title={copy.info} titleName={groupName}>
    <div className="group-info-drawer">{error && <p role="alert">{error}</p>}{content}{danger}</div>
    {modals}
  </ContextSlot>;
  return <>
    <HubDialog open onClose={onClose} title={copy.info} closeLabel={copy.close} size="lg"
      contentProps={{ "data-group-info": "" }} feedback={error ? <p role="alert">{error}</p> : null}
      footer={danger}>
      {content}
    </HubDialog>
    {modals}
  </>;
}

/** One row of the info card: an icon, its label, and what opens. */
function CardRow({ id, icon, label, end, onClick }: {
  id: string; icon: ReactNode; label: string; end?: ReactNode; onClick(): void;
}) {
  return <button type="button" className="group-card-row" data-group-card={id} onClick={onClick}>
    <span className="group-card-icon" aria-hidden="true">{icon}</span>
    <span className="group-card-label">{label}</span>
    {end}
    <ChevronRight size={16} aria-hidden="true" className="group-card-chevron" />
  </button>;
}
