import { GroupCallStage } from "./GroupCallStage";
import { useCameraJoin } from "../calls/cameraHooks";
import { CallJoinActions } from "../calls/CallJoinActions";
import { toast } from "../../shared/ui/overlay/toast";
import { joinGroupConversationCall } from "./groupVoice";
import { scopedSetOnScreen } from "../../bridge/scopedSpacesBridge";
import { placeOfSpace } from "../../app/shell/spaceTravel";
import { GroupPhoto } from "./GroupPhoto";
import { Phone, PhoneOff, Video, Users, ArrowLeft } from "lucide-react";
import { CameraIconButton } from "../calls/CameraViews";
import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation, useNavigate, useParams } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { groupInfo, type GroupInfo } from "../../bridge/groupsBridge";
import { productLocationState } from "../../app/router/routeDescriptors";
import { StageHeaderSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { MobileChatHeader } from "../../mobile/MobileChatHeader";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useCurrentSession } from "../../state/session/currentSession";
import {
  ScopedChannelView,
  scopedSpaceQueryStore,
  useScopedSpaceQuery,
  scopedChannelsKey,
  scopedMembersKey,
  scopedChannelMessagesKey,
  fetchScopedSpaceMembers,
  useScopedRouteQuerySync,
  jumpToScopedMessage,
  type ScopedJumpOutcome,
} from "../scopedSpaces/public";
import { SpaceReplyJumpProvider } from "../messageBody/replyJump";
import { useI18n } from "../../i18n/I18nProvider";
import { leaveScopedVoiceChannel } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { useGroups, refreshGroups } from "./groupData";
import { useGroupsCopy } from "./groupsCopy";
import { useGroupLabel } from "./groupMembers";
import { MessagesNav } from "../messages/MessagesNav";
import { LockedChatGate } from "../chatLock/LockedChatGate";
import { useChatLockHides } from "../chatLock/chatLockStore";
import { GroupInfoSheet } from "./GroupInfoSheet";
import "./groups.css";

export function GroupChatPage({ accountId, contacts, localName }: {
  accountId: string; contacts: readonly ContactSnapshot[]; localName: string | null;
}) {
  const { groupId } = useParams<{ groupId: string }>(), copy = useGroupsCopy(), label = useGroupLabel();
  const navigate = useNavigate(), data = useGroups(accountId), session = useCurrentSession();
  const [fetched, setFetched] = useState<{ id: string; info: GroupInfo } | null>(null);
  const [failed, setFailed] = useState(false), [sheet, setSheet] = useState(false);
  const [busy, setBusy] = useState(false);
  const composer = useRef<HTMLTextAreaElement>(null), jumpGeneration = useRef(0);
  const info = data.groups.find(g => g.groupId === groupId) ??
    (fetched && fetched.id === groupId ? fetched.info : null);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(groupId ?? ""));
  const memberEntry = useScopedSpaceQuery(accountId, scopedMembersKey(groupId ?? ""));
  const entry = useScopedSpaceQuery(accountId,
    scopedChannelMessagesKey(groupId ?? "", info?.textChannelId ?? ""));
  const [highlight, setHighlight] = useState<string | null>(null);
  const { localeTag, messages } = useI18n();
  // #173: the group's own route raises the gate while the session is closed and redraws the chat
  // the moment the gate passes.
  const lockedGroup = useChatLockHides(groupId !== undefined ? `group:${groupId}` : null);
  const mobile = isMobileRuntime(), contextColumn = useContextColumn();
  const openDetails = () => { setSheet(true); if (mobile) contextColumn.reveal(); };
  const closeDetails = () => { setSheet(false); if (mobile) contextColumn.hide(); };
  // The gate took the page: the details and a jump still on its way do not wait behind it.
  useEffect(() => {
    if (!lockedGroup) return;
    ++jumpGeneration.current;
    setHighlight(null);
    setSheet(false);
    if (mobile && contextColumn.shown) contextColumn.hide();
  }, [lockedGroup]);
  // A phone's drawer also closes by an outside tap or back: the sheet goes with it.
  useEffect(() => { if (mobile && !contextColumn.shown) setSheet(false); },
    [mobile, contextColumn.shown]);
  const current = () => session?.accountId === accountId && session.current();
  useEffect(() => { setBusy(false); setSheet(false); }, [session?.epoch]);
  useEffect(() => {
    setFetched(null); setFailed(false); setSheet(false);
    ++jumpGeneration.current;
    return () => { ++jumpGeneration.current; };
  }, [accountId, groupId]);
  useEffect(() => {
    if (!groupId || !/^[a-f0-9]{64}$/u.test(groupId)) { setFailed(true); return; }
    if (data.groups.some(g => g.groupId === groupId)) return;
    let live = true;
    void groupInfo(groupId).then(info => {
      if (live && current()) setFetched({ id: groupId, info });
    }, () => { if (live) setFailed(true); });
    return () => { live = false; };
  }, [accountId, groupId, data.groups]);
  useScopedRouteQuerySync(scopedSpaceQueryStore, info && !info.syncing && !info.archived && !lockedGroup ?
    { kind: "channel", spaceId: info.groupId, channelId: info.textChannelId } : { kind: "none" });
  useEffect(() => {
    if (!info || info.syncing || info.archived || !channels) return;
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, info.groupId);
  }, [accountId, info?.groupId, info?.textChannelId, info?.syncing, info?.archived,
    info?.revision, channels?.kind]);
  useEffect(() => {
    if (!info || info.syncing || info.archived) return;
    void scopedSetOnScreen(info.groupId, info.textChannelId).catch(() => undefined);
    return () => { void scopedSetOnScreen(null, null).catch(() => undefined); };
  }, [info?.groupId, info?.textChannelId, info?.syncing, info?.archived]);
  const jump = useCallback(async (operation: string): Promise<ScopedJumpOutcome> => {
    if (!info) return "stale";
    const mine = ++jumpGeneration.current;
    const result = await jumpToScopedMessage({ store: scopedSpaceQueryStore,
      spaceId: info.groupId, channelId: info.textChannelId,
      target: { createOperationId: operation },
      isCurrent: () => mine === jumpGeneration.current && current() });
    if (result === "loaded" && mine === jumpGeneration.current) {
      const messages = scopedSpaceQueryStore.getState().entries[
        scopedChannelMessagesKey(info.groupId, info.textChannelId)];
      if (messages?.kind === "messages") setHighlight(messages.messages.find(
        m => m.createOperationId === operation)?.messageId ?? null);
    }
    return result;
  }, [accountId, info?.groupId, info?.textChannelId]);
  // My Yapps opens a group's Yapp by scrolling to the message that carries it.
  const routeLocation = useLocation();
  const consumedRouteJump = useRef<string | null>(null);
  useEffect(() => {
    const request = (routeLocation.state as { jumpToOperationId?: unknown } | null)?.jumpToOperationId;
    if (typeof request !== "string" || !/^[a-f0-9]{64}$/.test(request) || !info || info.syncing || info.archived
      || lockedGroup || consumedRouteJump.current === `${routeLocation.key}:${request}`) return;
    consumedRouteJump.current = `${routeLocation.key}:${request}`;
    void jump(request);
  }, [routeLocation, info?.groupId, info?.syncing, info?.archived, jump, lockedGroup]);
  async function join(video = false) {
    if (!info || busy) return;
    setBusy(true);
    try {
      const joined = await joinGroupConversationCall(info, video);
      if (current()) {
        if (!joined) void toast.show({ tone: "warning", title: copy.failed });
        refreshGroups();
      }
    } catch { if (current()) void toast.show({ tone: "warning", title: copy.callBusy }); }
    finally { if (current()) setBusy(false); }
  }
  const cameraJoin = useCameraJoin(info?.canStream === true);
  const members = memberEntry?.kind === "members" ? memberEntry.members : null;
  const owner = members?.find(m => m.isOwner)?.accountId ?? (info?.isOwner ? accountId : null);
  const channel = channels?.kind === "channels" ? channels.channels.find(
    c => c.channelId === info?.textChannelId && c.channelType === "text") : null;
  const call = info ? data.calls[info.groupId] : null;
  const callDisabled = !info || info.syncing || info.archived || busy;
  // In this group's call the header holds its controls, not a second way to start it.
  const callButton = call?.localJoined ? <>
    <HubIconButton label={messages.calls.hangUp} tone="danger" icon={<PhoneOff size={20} />}
      disabled={busy} onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)} />
    {info?.canStream === true && <CameraIconButton mayStream />}
  </> : <>
    <HubIconButton label={copy.call} icon={<Phone size={20} />}
      disabled={callDisabled} onClick={() => void join()} />
    {cameraJoin && <HubIconButton label={copy.videoCall} icon={<Video size={20} />}
      disabled={callDisabled} onClick={() => void join(true)} />}
  </>;
  const title = info ? label(info) : copy.groups;
  const locked = groupId !== undefined && lockedGroup;
  const memberCount = info ? new Intl.NumberFormat(localeTag).format(info.memberCount) : "";
  const subtitle = info ? copy.memberCount(memberCount) : copy.syncing;
  const header = <div className="group-chat-header">
    <button type="button" className="group-header-identity" disabled={!info} onClick={openDetails}
      aria-label={`${copy.info}: ${title}`}>
      {info ? <GroupPhoto info={info} size="lg" />
        : <HubAvatar name={copy.groups} size="lg" glyph={<Users />} />}
      <span className="group-header-copy">
        <strong dir="auto">{title}</strong><span>{subtitle}</span>
      </span>
    </button>{callButton}
  </div>;
  const naming = { localAccountId: accountId, localName, youLabel: copy.member, contacts,
    memberNames: new Map(members?.flatMap(m => m.displayName ?
      [[m.accountId, m.displayName] as const] : []) ?? []) };
  return <SpaceReplyJumpProvider value={jump}>
    <MessagesNav accountId={accountId} contacts={contacts}
      active={{ type: "group", groupId: groupId ?? null }} />
    <StageHeaderSlot>{!mobile && !locked && header}</StageHeaderSlot>
    {mobile && !locked && <MobileChatHeader name={title} subtitle={subtitle}
      label={`${copy.info}: ${title}`} disabled={!info}
      onOpen={openDetails} calls={callButton} avatar={info ? <GroupPhoto info={info} size="md" />
        : <HubAvatar name={copy.groups} size="md" glyph={<Users />} />} />}
    <section className="group-chat-stage" data-group-chat="" aria-label={title}>
      {locked ? <LockedChatGate chat={`group:${groupId}`} name={title} /> : <>
      {info && <GroupCallStage groupId={info.groupId} />}
      {info?.ongoingCall && !call?.localJoined && <div className="group-call-banner">
        <Phone size={18} /><span>{call?.video ? copy.ongoingVideo : copy.ongoing}</span>
        <CallJoinActions video={call?.video === true} canStream={info.canStream}
          voiceLabel={copy.join} disabled={busy} onJoin={() => void join()}
          onCamera={() => void join(true)} />
      </div>}
      {!info ? <div className="group-list-empty">
        <p>{failed ? copy.unavailable : copy.syncing}</p>
        <HubButton icon={<ArrowLeft size={16} />} onClick={() => void navigate("/messages/classic",
          { state: productLocationState(accountId) })}>{copy.back}</HubButton>
      </div> : info.archived ? <p className="group-list-empty">{copy.deleted}</p>
        : info.syncing || !channel ? <p className="group-list-empty">{copy.syncing}</p>
        : <ScopedChannelView key={`${accountId}:${info.groupId}`} accountId={accountId}
          spaceId={info.groupId} spaceName={title} composerPlaceholder={copy.messagePlaceholder} group
          place={placeOfSpace(info.groupId)} channel={{ ...channel, name: title }} entry={entry}
          localName={localName} contacts={contacts} ownerAccountId={owner} members={members}
          roles={[]}
          canDeleteOthers={info.isOwner || info.isAdmin} canPin={info.isOwner || info.isAdmin}
          canAttachFiles canReact
          highlightId={highlight}
          onHighlightEnd={() => setHighlight(null)} composerRef={composer} />}
      </>}
    </section>
    {sheet && info && !locked && <GroupInfoSheet key={`${accountId}:${info.groupId}`} accountId={accountId}
      info={info} contacts={contacts} members={members ?? []} localName={localName} naming={naming}
      onShow={jump} onClose={closeDetails} />}
  </SpaceReplyJumpProvider>;
}
