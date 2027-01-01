import { useCallback, useEffect, useMemo, useRef } from "react";
import { useNavigate } from "react-router";
import type { AppSnapshot, ContactSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import type { ChatKey } from "../../groups/chatModel";
import { useGroups } from "../../groups/groupData";
import { useGroupLabel } from "../../groups/groupMembers";
import { useGroupsCopy } from "../../groups/groupsCopy";
import { friendName } from "../../people/personName";
import { placeOfSpace } from "../../../app/shell/spaceTravel";
import { HubTimelinePolicyContext } from "../../../shared/ui/composite/HubTimeline";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { ConversationPanel } from "../../messages/ConversationPanel";
import { LockedChatGate } from "../../chatLock/LockedChatGate";
import { useChatLockHides } from "../../chatLock/chatLockStore";
import { CanvasChatSurface } from "../../messages/appearance/CanvasChatSurface";
import { SpaceReplyJumpProvider } from "../../messageBody/replyJump";
import { ScopedChannelView } from "../../scopedSpaces/ScopedChannelView";
import { ScopedChannelSearchPanel } from "../../scopedSpaces/ScopedChannelSearchPanel";
import { loadScopedChannelMessages } from "../../scopedSpaces/scopedChannelMessagesQuery";
import { useScopedAuthorMembers } from "../../scopedSpaces/scopedAuthorMembers";
import { fetchScopedSpaceRoles } from "../../scopedSpaces/scopedSpaceQueries";
import { scopedChannelMessagesKey, scopedRolesKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import { scopedSearchKey, scopedSearchStore, searchScopedChannelMessages, useScopedSearchQuery } from "../../scopedSpaces/scopedSearchQuery";
import { jumpToScopedMessage, type ScopedJumpTarget } from "../../scopedSpaces/scopedSearchJump";
import { scopedMemberNames } from "../../scopedSpaces/scopedTimelineAdapter";
import { showOnScreen, leaveOnScreen } from "../../scopedSpaces/scopedOnScreen";
import { onboardingGate } from "../../scopedSpaces/onboarding/onboardingModel";
import { useSpaceOnboardingStatus } from "../../scopedSpaces/onboarding/useSpaceOnboardingStatus";
import { buildSpaceChannelRoute, productLocationState } from "../../../app/router/routeDescriptors";
import { sourceKey, type ConversationSource, type RoomSource, type SpaceRoom, type WorkspaceSource } from "../model/types";
import { lockableChat, sourceAvailability, scopedSourceIds, underlyingSource } from "./sourceModel";
import { useWorkspaceScopedData } from "./useWorkspaceScopedData";
import { WorkspaceVoiceContent, WorkspaceShareContent } from "./WorkspaceVoiceContent";
import { WorkspaceSpaceContent } from "./WorkspaceSpaceContent";
import { WorkspaceSourceInspector } from "./WorkspaceSourceTools";
import { useWorkspaceHighlight, publishWorkspaceJump } from "./workspaceJumps";
import "./workspaceSources.css";

export interface WorkspaceSourceContentProps {
  source: WorkspaceSource;
  accountId: string;
  contacts: readonly ContactSnapshot[];
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
  focused: boolean;
  onClose(): void;
  /** Submitted query; Space search is backend-powered, DM search covers loaded rows. */
  searchQuery?: string;
  onSearchCount?(count: number): void;
  onSearchClose?(): void;
  onOpenSource?(source: ConversationSource): boolean | void;
  /** A Space window shows `room` from now on (`WorkspaceSpaceContent`). */
  onSelectRoom?(room: SpaceRoom): void;
}
/** What one room or conversation view takes: never a whole Space. */
export type RoomContentProps = Omit<WorkspaceSourceContentProps, "source"> & { source: RoomSource };

/** Route owner calls once with its focused visible source; never once per tile. */
export function useWorkspaceOnScreen(source: RoomSource | null): void {
  const ids = source === null ? null : scopedSourceIds(source);
  const spaceId = ids?.spaceId ?? null, channelId = ids?.channelId ?? null;
  useEffect(() => {
    if (spaceId === null || channelId === null) return;
    showOnScreen(spaceId, channelId);
    return () => leaveOnScreen(spaceId);
  }, [spaceId, channelId]);
}

/**
 * Only mount for visible windows. Unmounting releases query readers, not the account call. A chat
 * window takes the reader's chat appearance (`CanvasChatSurface`).
 */
export function WorkspaceSourceContent(props: WorkspaceSourceContentProps) {
  const policy = useMemo(() => ({ windowing: "always" as const, announce: props.focused }), [props.focused]);
  const { source } = props;
  return <HubTimelinePolicyContext.Provider value={policy}>
    {source.kind === "space" ? <WorkspaceSpaceContent {...props} source={source} /> : <RoomContent {...props} source={source} />}
  </HubTimelinePolicyContext.Provider>;
}

/**
 * One room or conversation: a window of its own, or the room a Space window shows. #173: nothing of
 * a locked chat mounts, and so nothing of it loads, while the session is closed; the chat (or its
 * files, pins or search) mounts anew the moment the gate passes.
 */
export function RoomContent(props: RoomContentProps) {
  const { source } = props;
  const chat = lockableChat(source);
  const locked = useChatLockHides(chat);
  if (chat !== null && locked) {
    const gate = <LockedSource accountId={props.accountId} contacts={props.contacts} source={source} chat={chat} />;
    return source.kind === "pins" || source.kind === "files" ? gate
      : <CanvasChatSurface accountId={props.accountId} chatId={sourceKey(source)}>{gate}</CanvasChatSurface>;
  }
  return <>
    {source.kind === "dm" ? <CanvasChatSurface accountId={props.accountId} chatId={sourceKey(source)}><DirectContent {...props} peerId={source.peerId} /></CanvasChatSurface>
      : source.kind === "channel" || source.kind === "group" ? <CanvasChatSurface accountId={props.accountId} chatId={sourceKey(source)}><ChannelContent {...props} /></CanvasChatSurface>
      : source.kind === "voice" || source.kind === "stage" ? <WorkspaceVoiceContent {...props} />
      : source.kind === "share" ? <WorkspaceShareContent {...props} />
      : <WorkspaceSourceInspector {...props} source={source.source} kind={source.kind} placement="window" />}
  </>;
}

function LockedSource({ accountId, contacts, source, chat }: Pick<RoomContentProps, "accountId" | "contacts" | "source"> & { chat: ChatKey }) {
  const { messages } = useI18n();
  const groups = useGroups(accountId), label = useGroupLabel(), copy = useGroupsCopy();
  const target = underlyingSource(source);
  const contact = target.kind === "dm" ? contacts.find(row => row.accountId === target.peerId) : undefined;
  const group = target.kind === "group" ? groups.groups.find(row => row.groupId === target.groupId) : undefined;
  return <LockedChatGate chat={chat} name={contact ? friendName(contact, messages) : group ? label(group) : copy.untitled} />;
}

export function SourceUnavailable({ loading = false, blocked = false, onRetry }: { loading?: boolean; blocked?: boolean; onRetry?(): void }) {
  const { messages } = useI18n();
  const text = messages.workspaces;
  return <div className="workspace-source-state" role="status">{loading ? text.loading : blocked ? text.personBlocked : onRetry ? text.windowUnavailable : text.sourceUnavailable}{onRetry && <HubButton size="sm" onClick={onRetry}>{text.tryAgain}</HubButton>}</div>;
}

function DirectContent({ accountId, contacts, canonicalRevision, onSnapshot, focused, peerId, searchQuery = "", onSearchCount }: RoomContentProps & { peerId: string }) {
  const contact = contacts.find(row => row.accountId === peerId);
  if (contact?.state !== "accepted") return <SourceUnavailable blocked={contact?.state === "blocked"} />;
  return <ConversationPanel accountId={accountId} contact={contact} canonicalRevision={canonicalRevision} onSnapshot={onSnapshot} placement="panel" readEnabled={focused} searchQuery={searchQuery} onSearchCount={onSearchCount} />;
}

function ChannelContent({ source, accountId, contacts, focused, searchQuery = "", onSearchCount, onSearchClose, onOpenSource }: RoomContentProps) {
  const { messages } = useI18n();
  const groupCopy = useGroupsCopy();
  const data = useWorkspaceScopedData(accountId, source);
  const { spaceId, channelId, channel, group, space, members, roles, localName } = data;
  const key = scopedChannelMessagesKey(spaceId, channelId);
  const entry = useScopedSpaceQuery(accountId, key);
  // A member who owes the Space's onboarding gets a prompt to its scene, not the channel; the
  // same exemptions and never-brick fallback as the scene (`useSpaceOnboardingStatus`).
  const navigate = useNavigate();
  const onboardingWatched = source.kind === "channel" && space !== null && space.isMember && !space.archived
    && !space.isOwner && !space.isAdmin;
  const onboardingStatus = useSpaceOnboardingStatus(spaceId, onboardingWatched);
  const owesOnboarding = onboardingWatched && onboardingGate(onboardingStatus.status) !== null;
  const availability = sourceAvailability(source, { contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, groups: data.groups.loading ? undefined : data.groups.groups, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  useEffect(() => {
    if (availability !== "ready" || scopedSpaceQueryStore.getState().accountId !== accountId) return;
    const release = scopedSpaceQueryStore.getState().retainWorkspace(accountId, key);
    void loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId);
    // The Space's roles (a short list) colour and badge the authors, as in the Space view.
    if (source.kind !== "group" && scopedSpaceQueryStore.getState().entries[scopedRolesKey(spaceId)] === undefined) void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
    return release;
  }, [accountId, spaceId, channelId, key, availability, source.kind]);
  // The authors on the loaded pages are named from their own member rows, read by id and shared
  // by every window of the Space: never the whole roster (`scopedAuthorMembers.ts`).
  const authorIds = useMemo(() => entry?.kind === "messages" ? entry.messages.map(message => message.authorAccountId) : [], [entry]);
  const shownMembers = useScopedAuthorMembers(accountId, availability === "ready" ? spaceId : "", members?.kind === "members" ? members.members : null, authorIds);
  const composer = useRef<HTMLTextAreaElement>(null);
  const highlight = useWorkspaceHighlight(accountId, spaceId, channelId);
  const setHighlight = useCallback((messageId: string | null) => publishWorkspaceJump(accountId, spaceId, channelId, messageId), [accountId, spaceId, channelId]);
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, [accountId, spaceId, channelId]);
  const jump = useCallback(async (target: ScopedJumpTarget) => {
    const mine = ++generation.current;
    const result = await jumpToScopedMessage({ store: scopedSpaceQueryStore, spaceId, channelId, target, isCurrent: () => mine === generation.current && scopedSpaceQueryStore.getState().accountId === accountId });
    if (result === "loaded" && mine === generation.current) {
      const rows = scopedSpaceQueryStore.getState().entries[key];
      if (rows?.kind === "messages") setHighlight(rows.messages.find(row => "messageId" in target ? row.messageId === target.messageId : row.createOperationId === target.createOperationId)?.messageId ?? null);
      onSearchClose?.();
    }
    return result;
  }, [accountId, spaceId, channelId, key, onSearchClose, setHighlight]);
  const query = searchQuery.trim();
  const search = useScopedSearchQuery(spaceId, channelId);
  useEffect(() => {
    if (!query) return undefined;
    const release = scopedSearchStore.getState().retain(scopedSearchKey(spaceId, channelId));
    if (availability === "ready") void searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, query);
    return release;
  }, [spaceId, channelId, query, availability]);
  useEffect(() => { onSearchCount?.(query ? search?.results.length ?? 0 : 0); }, [query, search?.results.length, onSearchCount]);
  const naming = useMemo(() => ({ localAccountId: accountId, localName, youLabel: messages.messages.authorYou, contacts, memberNames: scopedMemberNames(shownMembers ?? []) }), [accountId, localName, messages.messages.authorYou, contacts, shownMembers]);
  if (availability !== "ready" || channel === null) return <SourceUnavailable loading={availability === "loading"} />;
  if (owesOnboarding) {
    return <div className="workspace-source-state" role="status">
      {messages.spaceOnboarding.panelPrompt}
      <HubButton size="sm" variant="primary" onClick={() => void navigate(buildSpaceChannelRoute(spaceId, channelId), { state: productLocationState(accountId) })}>{messages.spaceOnboarding.panelOpen}</HubButton>
    </div>;
  }
  if (query) return <div className="workspace-source-tool"><ScopedChannelSearchPanel spaceId={spaceId} channelId={channelId} channelName={group ? data.name : channel.name} naming={naming} onClose={() => onSearchClose?.()} onJump={messageId => jump({ messageId })} onReturnToField={() => {}} />{onSearchClose && <HubButton size="sm" onClick={onSearchClose}>{messages.workspaces.backToChat}</HubButton>}</div>;
  const isGroup = source.kind === "group";
  const channelList = data.channels?.kind === "channels" ? data.channels.channels : [];
  return <SpaceReplyJumpProvider value={operation => jump({ createOperationId: operation })}>
    <ScopedChannelView accountId={accountId} spaceId={spaceId} spaceName={data.name} group={isGroup} composerPlaceholder={isGroup ? groupCopy.messagePlaceholder : undefined} place={placeOfSpace(spaceId)} channel={isGroup && group ? { ...channel, name: data.name } : channel} channels={channelList} onOpenChannel={nextChannelId => source.kind === "channel" && onOpenSource ? onOpenSource({ kind: "channel", spaceId, channelId: nextChannelId }) : false} entry={entry} localName={localName} contacts={contacts} ownerAccountId={space?.ownerAccountId ?? null} members={shownMembers} roles={roles?.kind === "roles" ? roles.roles : null} canDeleteOthers={isGroup ? Boolean(group?.isOwner || group?.isAdmin) : data.permissions.includes("delete_others_messages")} canPin={isGroup ? Boolean(group?.isOwner || group?.isAdmin) : data.capabilities.pin} canAttachFiles={isGroup ? group !== undefined : data.capabilities.attachFiles} canReact={isGroup ? group !== undefined : data.permissions.includes("add_reactions")} highlightId={highlight} onHighlightEnd={() => setHighlight(null)} composerRef={composer} readEnabled={focused} placement="panel" />
  </SpaceReplyJumpProvider>;
}
