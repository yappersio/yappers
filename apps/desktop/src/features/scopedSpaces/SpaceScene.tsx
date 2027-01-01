// One Space's scene (design-system 8.6, 9.3, 10.2, 10.3): what the Spaces
// route shows of a Space in the shell's regions -- the Space header and the
// channel list in the nav column, the channel's header, the text channel or
// the voice stage in the stage, and the side panel in the context column --
// and the portal's arrival signal.
//
// A scene renders its region content into scene-owned host elements, and
// the scene on screen adopts those hosts into the shell's slots. So the
// route can keep up to two more scenes pre-rendered in hidden `<Activity>`
// (the last Space for instant back navigation, and a portal's destination
// while it travels), and showing one only moves its hosts: nothing
// remounts, and a hidden scene's effects (fetches, timers, observers)
// pause. A scene that leaves the screen parks its hosts in the route's
// connected, region-specific parking frames, saving scroll offsets and focus, and gets
// them back when it shows again. Without the shell (tests, galleries) the
// scene renders inline through the slots' own fallbacks.

import { canReportSpace, openReport } from "../reporting/reportStore";
import {
  ChevronDown, Flag, FolderPlus, ImageIcon, Inbox, MessageSquareWarning, Plus, Settings, UserPlus,
} from "lucide-react";
import {
  lazy,
  memo,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
  type Ref,
} from "react";
import { createPortal } from "react-dom";
import { mirrorMenuEntry, useMirrorControl } from "./ScopedMirrorControl";
import { useLocation, useNavigate } from "react-router";

import {
  ContextSlot,
  NavSlot,
  StageHeaderSlot,
  StageNoticeSlot,
  useContextColumn,
  useOwnContextToggle,
} from "../../app/shell/RegionSlots";
import { useStageNotices } from "../../app/shell/StageFrame";
import { registerShortcut } from "../../app/shell/shortcuts";
import { useSpaceHeaderFacts } from "../../app/shell/spacePresence";
import { spaceArrivalKey, useSpaceTravel, useTravelArrival } from "../../app/shell/spaceTravel";
import {
  buildSpaceChannelRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import type {
  ScopedChannelSummary,
  ScopedSpaceSummary,
  ScopedSyncingSpace,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { leaveSpaceMenuEntry } from "./leaveSpaceMenuEntry";
import { spaceNotificationsMenuEntry } from "../../app/notifications/spaceNotificationsMenu";
import { useStore } from "zustand";
import { notificationLevelsStore } from "../../app/notifications/notificationLevels";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { useDecor } from "../../shared/theme/decorSlots";
import type { VoiceContextMode } from "../../shared/theme/themePack";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { useSpaceArt } from "../../state/appearance/spaceArtStore";
import { SpaceReplyJumpProvider } from "../messageBody/replyJump";
import { ScopedSharedContent } from "../messages/sharedContent/ScopedSharedContent";
import { usePanelWanted } from "../../mobile/usePanelWanted";
import { useScopedAuthorMembers } from "./scopedAuthorMembers";
import { scopedSharedSignal } from "../messages/sharedContent/sharedRows";

import { ScopedChannelHeader, ScopedChannelHeaderSkeleton } from "./ScopedChannelHeader";
import type { ScopedChannelSearchFieldHandle } from "./ScopedChannelSearchField";
import { ScopedChannelSearchPanel } from "./ScopedChannelSearchPanel";
import { ScopedChannelSettingsPanel } from "./ScopedChannelSettingsPanel";
import { ScopedChannelSidebar, type ScopedChannelListActions } from "./ScopedChannelSidebar";
import { ScopedChannelLoading, ScopedChannelView } from "./ScopedChannelView";
import { ScopedCreateCategoryPrompt } from "./ScopedCreateCategoryPrompt";
import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import { ScopedInviteDialog } from "./ScopedInviteDialog";
import { ScopedMemberPanel } from "./ScopedMemberPanel";
import { ScopedOwnershipOfferNotice } from "./ScopedOwnershipOfferNotice";
import { ScopedPinnedPanel } from "./ScopedPinnedPanel";
import { ScopedForumView } from "./threads/ScopedForumView";
import { ScopedNewThreadDialog } from "./threads/ScopedNewThreadDialog";
import { ScopedThreadNameDialog } from "./threads/ScopedThreadNameDialog";
import { ScopedThreadPanel } from "./threads/ScopedThreadPanel";
import { ScopedThreadsList } from "./threads/ScopedThreadsList";
import { SidebarThreadsProvider } from "./threads/ScopedSidebarThreads";
import { ThreadActionsProvider, type ThreadActions } from "./threads/ThreadActionsContext";
import { clearThreadOpenRequest, setShownThread, useThreadOpenRequest } from "./threads/threadOpenRequest";
import { defaultThreadTitle } from "./threads/threadModel";
import { scopedCreateThread } from "../../bridge/scopedThreadsBridge";
import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { ScopedMemberLooksProvider } from "./ScopedRoleName";
import { ScopedSpaceSettingsPanel } from "./ScopedSpaceSettingsPanel";
import { SpaceRelaysTip } from "./ScopedSpaceRelayControls";
import { scopedSpaceRelays } from "../../bridge/scopedRelayBridge";
import { canOpenSpaceSettings } from "./ScopedSpaceSettingsSections";
import { ScopedSceneEmpty } from "./ScopedSpacesEmpty";
import { WebxdcAppRoom } from "../webxdc/WebxdcAppRoom";
import { HubStatusStage } from "../../shared/ui/overlay/HubStatusDialog";
import { SyncingSpaceActions } from "../../app/shell/SyncingSpaceDialog";
import { readSpaceAction } from "../../app/shell/spaceIntents";
import { spaceStillSyncing, syncingSpaceName } from "../../app/shell/syncingSpaceModel";
import { ScopedVoiceSession, useVoiceContextMode } from "./ScopedVoiceSession";
import { CallChat } from "./CallChat";
import { CallSurface } from "../calls/CallSurface";
import { useScopedVoiceStore } from "./scopedVoiceStore";
import { SpaceCover } from "./SpaceCover";
import { ScopedVoiceStage } from "./ScopedVoiceStage";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { SpaceBackdropDialog } from "./SpaceBackdropDialog";
import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { scopedChannelCapabilities } from "./scopedChannelPermissionsModel";
import { jumpToScopedMessage, type ScopedJumpOutcome, type ScopedJumpTarget } from "./scopedSearchJump";
import { clearScopedSearch, scopedSearchStore } from "./scopedSearchQuery";
import { leaveOnScreen, showOnScreen } from "./scopedOnScreen";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { scopedMayInstallApps, scopedMayMirror, scopedSpaceCapabilities, showKeysNeedUpdateBanner } from "./scopedSpaceCapabilities";
import { onboardingGate } from "./onboarding/onboardingModel";
import { SpaceOnboardingStage } from "./onboarding/SpaceOnboardingStage";
import { useSpaceOnboardingStatus } from "./onboarding/useSpaceOnboardingStatus";
import {
  fetchScopedChannelAccess,
  fetchScopedJoinRequests,
  fetchScopedSpaceChannels,
  fetchScopedSpaceModeration,
} from "./scopedSpaceQueries";
import {
  scopedChannelAccessKey,
  scopedChannelMessagesKey,
  scopedChannelPermissionsKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { groupScopedChannels, scopedListPhase } from "./scopedSpaceViewModel";
import { channelHeaderOwnsContextToggle } from "./membersPanelControl";
import { writeLastTextChannel } from "./lastTextChannel";
import { callChatChannel, landingChannel, rememberChannel,
  rememberedChannel } from "./spaceLanding";
import { scopedRefreshVisible } from "./scopedRefreshPolicy";
import { scopedAuthor, scopedMemberNames, type ScopedAuthorNaming } from "./scopedTimelineAdapter";
import { anatomyClass, anatomyProps } from "../../shared/ui/anatomy";
import { SceneHostsContext, ScenePresentation } from "./SceneActivity";
import type { SceneRegion } from "./sceneParking";
import { ScopedHeldMessagesNotice } from "./ScopedHeldMessagesNotice";
import { ScopedJoinRequestsNotice } from "./ScopedJoinRequestsSheet";
import { scopedJoinsStore, useScopedJoinRequestCount } from "./scopedJoins";
import { useScopedHeldCount } from "./useScopedHeldCount";


/**
 * The context column's content. `auto` is the default: Members beside a
 * text channel, the voice session beside the voice stage; anything the
 * reader opens replaces it until the Space changes.
 */
export type ScenePanel =
  | { kind: "auto" }
  | { kind: "none" }
  | { kind: "members" }
  /** Space settings; \`section\` opens one of its sections at once (Moderation, from the held-messages count). */
  | { kind: "settings"; section?: "moderation" }
  | { kind: "search"; channelId: string; previous: ScenePanel }
  | { kind: "pins"; channelId: string }
  | { kind: "shared"; channelId: string }
  /** A channel's Threads list. */
  | { kind: "threads"; channelId: string }
  /** One thread (its anchor), with what the opener knew of it. */
  | { kind: "thread"; channelId: string; anchor: string; summary?: ScopedThreadSummary; created?: boolean };

export type ResolvedPanel =
  | "none" | "members" | "settings" | "search" | "pins" | "shared" | "threads" | "thread" | "voice";

export interface SceneContextPresentation { title:string; titleName?:string; node:ReactNode }

/**
 * What the context column shows for a panel state on a channel of a type
 * (pure). Beside a voice channel the pack decides (`voiceContext`): the
 * voice session ("session"), the Space's own column, Members ("space"), or
 * no column ("none"); what the reader opens still shows.
 */
export function resolveScenePanel(
  panel: ScenePanel,
  channelType: ScopedChannelSummary["channelType"] | null,
  voiceContext: VoiceContextMode = "session",
): ResolvedPanel {
  const voice = channelType === "voice";
  switch (panel.kind) {
    case "auto":
      if (!voice) return "members";
      return voiceContext === "session" ? "voice" : voiceContext === "space" ? "members" : "none";
    case "none":
      return voice && voiceContext === "session" ? "voice" : "none";
    default:
      return panel.kind;
  }
}

/** The phone's voice view: desktop never fetches it or the decor it draws. */
const LazyMobileVoiceView = lazy(() => import("../../mobile/MobileVoiceView").then((module) => ({
  default: module.MobileVoiceView,
})));

/**
 * The next channel for Alt+Up/Down (pure): from the current one, wrapping,
 * skipping read channels for the unread variants; without a current channel
 * Down starts at the first and Up at the last.
 */
export function stepChannel(
  ordered: readonly ScopedChannelSummary[],
  currentId: string | null,
  direction: 1 | -1,
  unreadOnly: boolean,
): ScopedChannelSummary | null {
  const count = ordered.length;
  const index = ordered.findIndex((candidate) => candidate.channelId === currentId);
  const start = index >= 0 ? index : direction > 0 ? -1 : count;
  for (let offset = 1; offset <= count; offset += 1) {
    const candidate = ordered[(((start + direction * offset) % count) + count) % count];
    if (candidate === undefined || candidate.channelId === currentId) continue;
    if (unreadOnly && candidate.unreadCount === 0) continue;
    return candidate;
  }
  return null;
}

/**
 * Adopts the outer owner's exact regional host before content effects reconnect.
 * Ref cleanup parks only this placeholder's current host and records state without layout reads.
 */
function Adopt({ region }: { region: SceneRegion }) {
  const owner = useContext(SceneHostsContext);
  const adopt = useCallback(
    (element: HTMLDivElement | null) => {
      if (element === null || owner === null) return undefined;
      return owner.parking.adopt(region, element);
    },
    [owner, region],
  );
  return <div data-scope="space-scene" data-part="adopt" ref={adopt}  className={anatomyClass("space-scene", "adopt")} />;
}

export interface SpaceSceneProps {
  accountId: string;
  spaceId: string;
  /** The Space's summary once the list has it. */
  space: ScopedSpaceSummary | null;
  /**
   * The Space list's entry for this Space while this device holds nothing of it yet. Its state
   * takes the stage instead of the channel screens; `null` once the Space is here.
   */
  syncingEntry?: ScopedSyncingSpace | null;
  /** The Space's code among the reader's Spaces ("TKY"). */
  code: string;
  /** The routed channel, if any. */
  channelId: string | null;
  /** On screen (the route's selection), else pre-rendered hidden. */
  active: boolean;
  contacts: readonly ContactSnapshot[];
  localName: string | null;
  onSnapshot(snapshot: AppSnapshot): void;
}

// The header, members panel and voice stage share this one opener. Keeping
// visibility here leaves the scene and its portal children out of the modal
// commit, while the invite session stays mounted across closes.
const SceneInvite = memo(function SceneInvite({ ref, ...props }:
  Omit<ComponentProps<typeof ScopedInviteDialog>, "open" | "onClose"> & { ref: Ref<() => void> }) {
  const [open, setOpen] = useState(false);
  useImperativeHandle(ref, () => () => setOpen(true), []);
  return <ScopedInviteDialog {...props} open={open} onClose={() => setOpen(false)} />;
});

const SpaceSceneBody = memo(function SpaceSceneBody({
  accountId,
  spaceId,
  space,
  syncingEntry = null,
  code,
  channelId,
  active,
  contacts,
  localName,
  onSnapshot,
}: SpaceSceneProps) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  const notificationLocation = useLocation();
  const consumedNotificationJump = useRef<string | null>(null);
  const travel = useSpaceTravel();
  const sceneOwner = useContext(SceneHostsContext);
  const hosts = sceneOwner?.parking.hosts ?? null;
  const SpaceHeader = useDecor("SpaceHeader");
  const place = useSpaceArt(spaceId);
  const facts = useSpaceHeaderFacts(accountId, spaceId);
  const mirror = useMirrorControl(spaceId, accountId);

  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const channels = useMemo(() => (channelsEntry?.kind === "channels" ? channelsEntry.channels : []), [channelsEntry]);
  const categories = useMemo(
    () => (channelsEntry?.kind === "channels" ? channelsEntry.categories : []),
    [channelsEntry],
  );
  const channelsPhase = scopedListPhase(channelsEntry, channels.length);
  // The channel on screen: the routed one; without one, the landing channel at
  // once (the URL follows in an effect), or the remembered one while the list
  // loads, so a pre-rendered view is the one that stays.
  const shownId =
    channelId ?? (channelsPhase === "ready" ? landingChannel(spaceId, channels) : rememberedChannel(spaceId));
  const channel = channels.find((candidate) => candidate.channelId === shownId) ?? null;
  const shownType = channel?.channelType ?? null;
  const localVoice = useScopedVoiceStore(state => state.voice?.channel);
  const inVoice = localVoice?.spaceId === spaceId && localVoice.channelId === shownId;
  const callChat = inVoice ? callChatChannel(spaceId, channels, undefined, shownId ?? undefined) : null;
  // In a call the conversation on screen is the call's chat.
  const viewedId = active ? (callChat?.channelId ?? shownId) : null;
  const messagesEntry = useScopedSpaceQuery(accountId, scopedChannelMessagesKey(spaceId, shownId ?? ""));
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const moderationEntry = useScopedSpaceQuery(accountId, scopedModerationKey(spaceId));
  const requestsEntry = useScopedSpaceQuery(accountId, scopedJoinRequestsKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const loadedMembers = membersEntry?.kind === "members" ? membersEntry.members : null;
  // A large Space loads its members by the page: the authors on screen beyond it are read by id.
  const authorIds = useMemo(
    () => messagesEntry?.kind === "messages"
      ? messagesEntry.messages.map((message) => message.authorAccountId) : [],
    [messagesEntry],
  );
  const namedMembers = useScopedAuthorMembers(accountId, spaceId, loadedMembers, authorIds);
  const memberNames = useMemo(() => scopedMemberNames(namedMembers ?? []), [namedMembers]);
  const naming = useMemo<ScopedAuthorNaming>(
    () => ({ localAccountId: accountId, localName, youLabel: text.authorYou, contacts, memberNames }),
    [accountId, contacts, localName, memberNames, text.authorYou],
  );
  const ownershipOffer = rolesEntry?.kind === "roles"
    ? (rolesEntry.offers.find((offer) => offer.mine) ?? null)
    : null;
  const ownershipOwnerName =
    ownershipOffer === null || space?.ownerAccountId == null
      ? ""
      : scopedAuthor(space.ownerAccountId, naming).name;
  useStageNotices(ownershipOffer !== null);

  // A Space the account joined but this device holds nothing of yet still has a name from the
  // list or the invite; its channel list is not evidence of an empty Space (#186). A summary
  // that promises channels while the channel read comes back empty is not synced either.
  const unsynced = spaceStillSyncing(syncingEntry, space, channelsPhase === "empty");
  const name = space?.name ??
    (syncingEntry === null ? "" : syncingSpaceName(syncingEntry, messages.shell.switcher.syncingSpace));
  const isOwner = space?.isOwner ?? false;
  const isAdmin = space?.isAdmin ?? false;
  // A member who owes the Space's onboarding sees its steps in place of the channels. The owner and
  // the Admins never owe it, and a status that cannot be read never holds the Space back.
  const onboardingWatched =
    active && space?.isMember === true && !space.archived && !isOwner && !isAdmin && !unsynced;
  const onboardingStatus = useSpaceOnboardingStatus(spaceId, onboardingWatched);
  const owedOnboarding = onboardingWatched ? onboardingGate(onboardingStatus.status) : null;
  const onboardingLoading = onboardingWatched && onboardingStatus.phase === "loading";
  const permissions = space?.permissions ?? [];
  const capabilities = scopedSpaceCapabilities(space);
  const canManageChannels = capabilities.manageChannels;
  const canOpenSettings = canOpenSpaceSettings(isOwner, permissions);
  const canInvite = capabilities.invite;
  const canDeleteOthers = permissions.includes("delete_others_messages");
  // Pin, react, attach and stream are judged by the permissions in the channel on screen, which its
  // overrides adjust (7f); the Space's own stand in until the channel's answer arrives.
  const shownPermissionsEntry = useScopedSpaceQuery(accountId, scopedChannelPermissionsKey(spaceId, shownId ?? ""));
  const shownPermissions = shownPermissionsEntry?.kind === "channelPermissions" ? shownPermissionsEntry.permissions : null;
  const channelCapabilities = scopedChannelCapabilities(permissions, shownPermissions);

  // -- the side panel ---------------------------------------------------------
  const [panel, setPanel] = useState<ScenePanel>({ kind: "auto" });
  // The cover key is a read-only view of the Space's pinned relays; it exists only when the Space has
  // some, so a plain member never sees a button that opens an empty list (#197).
  const [spaceRelays, setSpaceRelays] = useState<string[] | null>(null);
  useEffect(() => {
    if (canOpenSettings || !space?.isMember || space.archived) { setSpaceRelays(null); return; }
    let current = true;
    setSpaceRelays(null);
    void scopedSpaceRelays(spaceId).then((value) => {
      if (current) setSpaceRelays(value.relays);
    }, () => { if (current) setSpaceRelays(null); });
    return () => { current = false; };
  }, [spaceId, canOpenSettings, space?.isMember, space?.archived]);
  const panelRef = useRef(panel);
  panelRef.current = panel;
  // The search field is open for one channel; another channel starts closed.
  const [searchOpenFor, setSearchOpenFor] = useState<string | null>(null);
  const searchOpen = shownId !== null && searchOpenFor === shownId;
  const voiceContext = useVoiceContextMode();
  const resolved = resolveScenePanel(panel, channel?.channelType ?? null, voiceContext);
  // The route's own panel buttons (Members, shared content) and the title bar's toggle work the
  // same column; the wiring also clears a column left hidden by an earlier, unrelated visit.
  const contextColumn = useContextColumn();
  const panelWanted = usePanelWanted(contextColumn.shown);
  const membersShown = resolved === "members" && contextColumn.shown;

  // A search belongs to its channel; channel settings close once their channel leaves the list.
  useEffect(() => {
    if (panel.kind === "search" && panel.channelId !== shownId) {
      clearScopedSearch(scopedSearchStore, spaceId, panel.channelId);
      setPanel(panel.previous);
    } else if (
      (panel.kind === "pins" || panel.kind === "shared" || panel.kind === "threads" || panel.kind === "thread") &&
      panel.channelId !== shownId
    ) {
      // Pins, shared content and threads belong to their channel.
      setPanel({ kind: "auto" });
    }
  }, [panel, shownId, spaceId]);
  // Channel settings (#55) are their own modal, not a context panel; they close once their channel
  // leaves the list.
  const [settingsChannel, setSettingsChannel] = useState<string | null>(null);
  useEffect(() => {
    if (settingsChannel !== null && channelsPhase === "ready" && !channels.some((candidate) => candidate.channelId === settingsChannel)) {
      setSettingsChannel(null);
    }
  }, [channels, channelsPhase, settingsChannel]);

  // Closing a side panel closes the column, as the header button that opened it does (one panel
  // at a time): the panel stays chosen under the hidden column, so the column closes with its
  // content in it and the next header button chooses again.
  const closePanel = useCallback(() => contextColumn.hide(), [contextColumn]);
  // A phone shows these buttons inside the panel itself, where they choose what it shows: pressing
  // the current one again keeps the panel open (its X, a swipe or Back closes it).
  const pressCurrentPanel = useCallback(() => {
    if (!isMobileRuntime()) closePanel();
  }, [closePanel]);

  const toggleMembers = useCallback(() => {
    if (membersShown) {
      pressCurrentPanel();
    } else {
      setPanel({ kind: "members" });
      contextColumn.reveal();
    }
  }, [contextColumn, pressCurrentPanel, membersShown]);

  const pinsShown = panel.kind === "pins" && panel.channelId === shownId && contextColumn.shown;
  const togglePins = useCallback(() => {
    if (shownId === null) return;
    if (pinsShown) {
      pressCurrentPanel();
      return;
    }
    setPanel({ kind: "pins", channelId: shownId });
    contextColumn.reveal();
  }, [contextColumn, pressCurrentPanel, pinsShown, shownId]);

  // The channel's media, files and links (test round 1, T23), opened by the header's button or Ctrl+Shift+F.
  const sharedShown = panel.kind === "shared" && panel.channelId === shownId && contextColumn.shown;
  const toggleShared = useCallback(() => {
    if (shownId === null) return;
    if (sharedShown) {
      pressCurrentPanel();
      return;
    }
    setPanel({ kind: "shared", channelId: shownId });
    contextColumn.reveal();
  }, [contextColumn, pressCurrentPanel, sharedShown, shownId]);
  const sharedSignal = useMemo(
    () => scopedSharedSignal(messagesEntry?.kind === "messages" ? messagesEntry.messages : []),
    [messagesEntry],
  );

  // -- threads (docs/design/threads.md) -------------------------------------------
  // The thread on screen fills the stage ("open full size"; a phone always shows it that way).
  const [threadFull, setThreadFull] = useState(false);
  // A request to open a thread or a list of another channel waits for the route to get there.
  const [pendingThread, setPendingThread] = useState<
    | { kind: "thread"; channelId: string; anchor: string; summary?: ScopedThreadSummary; created?: boolean }
    | { kind: "threads"; channelId: string }
    | null
  >(null);
  // The message a thread is being made on, and the channel it is in.
  const [nameFor, setNameFor] = useState<{ message: ScopedMessage; channelId: string } | null>(null);
  const threadComposerRef = useRef<HTMLTextAreaElement>(null);
  const [newThreadOpen, setNewThreadOpen] = useState(false);
  const threadsShown = panel.kind === "threads" && panel.channelId === shownId && contextColumn.shown;
  const toggleThreads = useCallback(() => {
    if (shownId === null) return;
    if (threadsShown) {
      pressCurrentPanel();
      return;
    }
    setThreadFull(false);
    setPanel({ kind: "threads", channelId: shownId });
    contextColumn.reveal();
  }, [contextColumn, pressCurrentPanel, shownId, threadsShown]);
  const requestThread = useCallback(
    (request: NonNullable<typeof pendingThread>) => {
      // A forum's list of threads is its own main view: there is no panel to open for it.
      const forum = channels.find((candidate) => candidate.channelId === request.channelId)?.channelType === "forum";
      if (request.kind === "threads" && forum) {
        if (request.channelId !== shownId) {
          void navigate(buildSpaceChannelRoute(spaceId, request.channelId), {
            state: productLocationState(accountId),
          });
        }
        return;
      }
      setPendingThread(request);
      if (request.channelId !== shownId) {
        void navigate(buildSpaceChannelRoute(spaceId, request.channelId), {
          state: productLocationState(accountId),
        });
      }
    },
    [accountId, channels, navigate, shownId, spaceId],
  );
  useEffect(() => {
    if (pendingThread === null || pendingThread.channelId !== shownId) return;
    setPendingThread(null);
    setThreadFull(pendingThread.kind === "thread" && isMobileRuntime());
    setPanel(
      pendingThread.kind === "thread"
        ? pendingThread
        : { kind: "threads", channelId: pendingThread.channelId },
    );
    contextColumn.reveal();
  }, [contextColumn, pendingThread, shownId]);
  const threadActions = useMemo<ThreadActions>(
    () => ({
      canCreate: channelCapabilities.createThreads,
      openThread: (target) => requestThread({ kind: "thread", ...target }),
      createThread: (message) => {
        if (shownId !== null) setNameFor({ message, channelId: shownId });
      },
      openThreadList: (target) => requestThread({ kind: "threads", channelId: target }),
    }),
    [channelCapabilities.createThreads, requestThread, shownId],
  );

  // -- search, jump and highlight ------------------------------------------------
  const searchRef = useRef<ScopedChannelSearchFieldHandle>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const [highlight, setHighlight] = useState<{ channelId: string; messageId: string } | null>(null);
  // Bumped by every new jump, search, closed search and channel change: an older jump neither loads nor highlights.
  const jumpGeneration = useRef(0);
  const cancelJumps = useCallback(() => {
    jumpGeneration.current += 1;
    setHighlight(null);
  }, []);
  const jump = useCallback(
    async (target: ScopedJumpTarget): Promise<ScopedJumpOutcome> => {
      if (shownId === null) return "stale";
      jumpGeneration.current += 1;
      const mine = jumpGeneration.current;
      const outcome = await jumpToScopedMessage({
        store: scopedSpaceQueryStore,
        spaceId,
        channelId: shownId,
        target,
        isCurrent: () => mine === jumpGeneration.current,
      });
      if (outcome === "loaded" && mine === jumpGeneration.current) {
        // A shared-content entry names its message by the operation that created it.
        const held = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, shownId)];
        const messageId =
          "messageId" in target
            ? target.messageId
            : held?.kind === "messages"
              ? held.messages.find((message) => message.createOperationId === target.createOperationId)?.messageId
              : undefined;
        if (messageId !== undefined) setHighlight({ channelId: shownId, messageId });
      }
      return outcome;
    },
    [shownId, spaceId],
  );
  const jumpToMessage = useCallback((messageId: string) => jump({ messageId }), [jump]);
  const jumpToOperation = useCallback((createOperationId: string) => jump({ createOperationId }), [jump]);
  useEffect(() => {
    const request = (notificationLocation.state as { jumpToOperationId?: unknown } | null)?.jumpToOperationId;
    if (typeof request !== "string" || !/^[a-f0-9]{64}$/.test(request) || !shownId ||
      notificationLocation.pathname !== buildSpaceChannelRoute(spaceId, shownId) || consumedNotificationJump.current === `${notificationLocation.key}:${request}`) return;
    consumedNotificationJump.current = `${notificationLocation.key}:${request}`;
    void jumpToOperation(request);
  }, [notificationLocation, shownId, spaceId, jumpToOperation]);
  useEffect(
    () => () => {
      jumpGeneration.current += 1;
    },
    [shownId],
  );
  const endHighlight = useCallback((messageId: string) => {
    setHighlight((current) => (current?.messageId === messageId ? null : current));
  }, []);

  const closeSearch = useCallback(() => {
    setSearchOpenFor(null);
    cancelJumps();
    if (panel.kind !== "search") return;
    clearScopedSearch(scopedSearchStore, spaceId, panel.channelId);
    setPanel(panel.previous);
  }, [cancelJumps, panel, spaceId]);

  // -- fetches while on screen (hidden scenes' effects pause) -----------------
  useEffect(() => {
    if (resolved === "members") void fetchScopedSpaceModeration(scopedSpaceQueryStore, spaceId);
    // The requests belong to whoever may invite (the backend lists them for `invite`).
    if (resolved === "settings" && canInvite) void fetchScopedJoinRequests(scopedSpaceQueryStore, spaceId);
  }, [canInvite, resolved, spaceId]);
  const settingsChannelId = canManageChannels ? settingsChannel : null;
  const accessEntry = useScopedSpaceQuery(accountId, scopedChannelAccessKey(spaceId, settingsChannelId ?? ""));
  useEffect(() => {
    if (settingsChannelId !== null) void fetchScopedChannelAccess(scopedSpaceQueryStore, spaceId, settingsChannelId);
  }, [settingsChannelId, spaceId]);
  // What the account may do in the channel on screen, and in the one whose settings are open.
  useEffect(() => {
    if (shownId !== null) void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, shownId);
  }, [shownId, spaceId]);
  const canEditPermissions = capabilities.manageRoles;
  const settingsPermissionsId = canEditPermissions ? settingsChannelId : null;
  const settingsPermissionsEntry = useScopedSpaceQuery(
    accountId,
    scopedChannelPermissionsKey(spaceId, settingsPermissionsId ?? ""),
  );
  useEffect(() => {
    if (settingsPermissionsId !== null && settingsPermissionsId !== shownId) {
      void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, settingsPermissionsId);
    }
  }, [settingsPermissionsId, shownId, spaceId]);

  // P-PRESENCE-SCALE: the backend learns the Space and channel on screen, and that none is when
  // this scene stops showing.
  useEffect(() => {
    if (!active) return undefined;
    showOnScreen(spaceId, viewedId);
    return () => leaveOnScreen(spaceId);
  }, [active, spaceId, viewedId]);

  // -- landing: the channel on screen is remembered; a bare Space route follows it --
  useEffect(() => {
    if (!active || shownId === null) return;
    if (channelId !== null) {
      // #214: the voice stage's chat falls back to the last text channel this device showed here.
      if (shownType === "text") writeLastTextChannel(spaceId, channelId);
      // A phone reopens a Space on its channel list and last text channel, never inside a voice room.
      if (!isMobileRuntime() || (shownType !== null && shownType !== "voice")) rememberChannel(spaceId, channelId);
      return;
    }
    if (channelsPhase !== "ready") return;
    // The landing channel's page starts loading now, not after the URL follows.
    if (scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, shownId)] === undefined) {
      void loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, shownId);
    }
    void navigate(buildSpaceChannelRoute(spaceId, shownId), { replace: true, state: productLocationState(accountId) });
  }, [accountId, active, channelId, channelsPhase, navigate, shownId, shownType, spaceId]);

  // F2: a channel marked stale while off screen reads again once it is shown.
  useEffect(() => {
    if (!active || shownId === null || messagesEntry?.kind !== "messages" || messagesEntry.stale !== true) return;
    void loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, shownId);
  }, [active, messagesEntry, shownId, spaceId]);

  // -- arrival: once the channel on screen has what it shows -------------------
  const messagesPhase = scopedListPhase(
    messagesEntry,
    messagesEntry?.kind === "messages" ? messagesEntry.messages.length : 0,
  );
  const arrived =
    channelsPhase !== "loading" && (channel === null || channel.channelType === "voice" || channel.channelType === "forum" || messagesPhase !== "loading");
  useTravelArrival(active ? spaceArrivalKey(spaceId) : null, arrived);

  // -- keys (on screen only) ----------------------------------------------------
  const ordered = useMemo(
    () => groupScopedChannels(channels, categories).flatMap((group) => group.channels),
    [categories, channels],
  );
  const latest = useRef({ ordered, shownId, channel, toggleShared });
  latest.current = { ordered, shownId, channel, toggleShared };
  useEffect(() => {
    if (!active) return undefined;
    const step = (direction: 1 | -1, unreadOnly: boolean) => {
      const next = stepChannel(latest.current.ordered, latest.current.shownId, direction, unreadOnly);
      if (next === null) return false;
      travel({ spaceId, channelId: next.channelId, keyboard: true });
      return true;
    };
    const unregister = [
      registerShortcut({
        id: "search",
        scope: "route",
        keys: [{ key: "f", ctrl: true }],
        editable: true,
        run: () => {
          if (latest.current.channel?.channelType !== "text" && latest.current.channel?.channelType !== "forum") return false;
          searchRef.current?.focus();
          return true;
        },
      }),
      registerShortcut({
        id: "sharedContent",
        scope: "route",
        keys: [{ key: "f", ctrl: true, shift: true }],
        editable: true,
        run: () => {
          if (latest.current.channel?.channelType !== "text") return false;
          latest.current.toggleShared();
          return true;
        },
      }),
      registerShortcut({
        id: "previousChannel",
        scope: "route",
        keys: [{ key: "ArrowUp", alt: true }],
        editable: true,
        run: () => step(-1, false),
      }),
      registerShortcut({
        id: "nextChannel",
        scope: "route",
        keys: [{ key: "ArrowDown", alt: true }],
        editable: true,
        run: () => step(1, false),
      }),
      registerShortcut({
        id: "previousUnread",
        scope: "route",
        keys: [{ key: "ArrowUp", alt: true, shift: true }],
        editable: true,
        run: () => step(-1, true),
      }),
      registerShortcut({
        id: "nextUnread",
        scope: "route",
        keys: [{ key: "ArrowDown", alt: true, shift: true }],
        editable: true,
        run: () => step(1, true),
      }),
    ];
    return () => {
      for (const release of unregister) release();
    };
  }, [active, spaceId, travel]);

  // -- dialogs -------------------------------------------------------------------
  const [createChannelOpen, setCreateChannelOpen] = useState(false);
  // The category a category's "+" opened Create channel in.
  const [createChannelCategory, setCreateChannelCategory] = useState<string | null>(null);
  const [createCategoryOpen, setCreateCategoryOpen] = useState(false);
  const [backdropOpen, setBackdropOpen] = useState(false);
  const invite = useRef<(() => void) | null>(null);
  const openInvite = useCallback(() => invite.current?.(), []);
  // A Space menu on another surface (dock, Home, Spaces, phone) navigates here with the panel it
  // wants; open it once the scene is on screen, and only where the reader may use it.
  const consumedSpaceAction = useRef<string | null>(null);
  useEffect(() => {
    if (!active) return;
    const action = readSpaceAction(notificationLocation.state);
    if (action === null) return;
    const key = `${notificationLocation.key}:${action}`;
    if (consumedSpaceAction.current === key) return;
    consumedSpaceAction.current = key;
    if (action === "invite" && canInvite) openInvite();
    else if (action === "settings" && canOpenSettings) setPanel({ kind: "settings" });
  }, [active, canInvite, canOpenSettings, notificationLocation, openInvite]);

  // -- stable handlers for the channel list and the channel view ----------------------
  // Every entry point (the row's menu, its gear) opens the same modal; the gear again closes it.
  const openChannelSettings = useCallback(
    (target: string) => setSettingsChannel((current) => (current === target ? null : target)),
    [],
  );
  const openStage = useCallback(
    (target: string) =>
      void navigate(buildSpaceChannelRoute(spaceId, target), { state: productLocationState(accountId) }),
    [accountId, navigate, spaceId],
  );
  const createChannelIn = useCallback((categoryId: string | null) => {
    setCreateChannelCategory(categoryId);
    setCreateChannelOpen(true);
  }, []);
  const createChannel = useCallback(() => createChannelIn(null), [createChannelIn]);
  const createCategory = useCallback(() => setCreateCategoryOpen(true), []);
  const channelListActions = useMemo<ScopedChannelListActions | null>(
    () =>
      canManageChannels
        ? {
            canManageRoles: capabilities.manageRoles,
            openSettings: openChannelSettings,
            createChannel: createChannelIn,
            createCategory,
          }
        : null,
    [canManageChannels, capabilities.manageRoles, createCategory, createChannelIn, openChannelSettings],
  );
  const retryChannels = useCallback(() => {
    void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId);
  }, [spaceId]);

  // -- region content --------------------------------------------------------------
  const joinRequests = useScopedJoinRequestCount(spaceId);
  // Held messages wait in Moderation for the members who may approve them (#51).
  const heldCount = useScopedHeldCount(spaceId, active && capabilities.moderateMessages && canOpenSettings);
  const openHeldMessages = useCallback(() => setPanel({ kind: "settings", section: "moderation" }), []);
  const menuEntries: HubMenuEntry[] = [];
  // The notifications entry shows the mute and the level, so it renders again when either changes.
  useNotificationPreferences((state) => state.preferences);
  useStore(notificationLevelsStore, (state) => state.levels);
  if (canInvite) {
    menuEntries.push({
      id: "invite",
      label: text.invitePeople,
      icon: <UserPlus aria-hidden="true" />,
      onSelect: openInvite,
    });
  }
  if (heldCount > 0) {
    menuEntries.push({
      id: "held-messages",
      label: messages.wordFilter.section.heldMenuEntry(heldCount),
      icon: <MessageSquareWarning aria-hidden="true" />,
      onSelect: openHeldMessages,
    });
  }
  if (canInvite && joinRequests > 0) {
    menuEntries.push({
      id: "join-requests",
      label: `${text.joinRequestsTitle} (${joinRequests})`,
      icon: <Inbox aria-hidden="true" />,
      onSelect: () => scopedJoinsStore.getState().openSheet(spaceId),
    });
  }
  if (canOpenSettings) {
    menuEntries.push({
      id: "settings",
      label: text.spaceSettings,
      icon: <Settings aria-hidden="true" />,
      onSelect: () => setPanel({ kind: "settings" }),
    });
  }
  if (canManageChannels) {
    menuEntries.push({
      id: "create-channel",
      label: text.createChannel,
      icon: <Plus aria-hidden="true" />,
      onSelect: createChannel,
    });
    menuEntries.push({
      id: "create-category",
      label: text.createCategory,
      icon: <FolderPlus aria-hidden="true" />,
      onSelect: createCategory,
    });
  }
  menuEntries.push(spaceNotificationsMenuEntry(spaceId, messages.notifications));
  menuEntries.push({
    id: "backdrop",
    label: text.changeBackdrop,
    icon: <ImageIcon aria-hidden="true" />,
    onSelect: () => setBackdropOpen(true),
  });
  if (space?.isMember && !space.archived && canReportSpace(spaceId)) {
    menuEntries.push({
      id: "report-space", label: messages.reporting.reportSpace, tone: "danger",
      icon: <Flag aria-hidden="true" />,
      onSelect: () => openReport({
        kind: "space", name, spaceId, spaceName: name,
        accountId: null, channelId: null, messageId: null, evidence: [],
      }),
    });
  }
  // A phone cannot serve while in the background, so mirroring stays a desktop choice.
  if (!isMobileRuntime() && scopedMayMirror(space)) menuEntries.push(mirrorMenuEntry(mirror, text.mirrorOnDevice));
  if (space?.isMember && !space.isOwner && !space.archived) {
    menuEntries.push({ kind: "separator", id: "leave-separator" }, leaveSpaceMenuEntry(spaceId, messages, confirm));
  }
  if (unsynced) menuEntries.length = 0;

  const status =
    channelsEntry === null || channelsPhase === "loading"
      ? "loading"
      : scopedRefreshVisible(channelsEntry)
        ? "refreshing"
        : channelsEntry.status === "error"
          ? "error"
          : "ready";

  const headerFacts = unsynced
    ? { syncing: null, members: null, online: null, peers: null }
    : facts;
  const navHeader = (
    <div {...anatomyProps("div", {
        "data-scope": "space-nav",
        "data-part": "header",
      })} >
      <SpaceCover spaceId={spaceId} code={code} place={place} />
      <SpaceHeader
        space={{ id: spaceId, name, code }}
        place={place}
        status={unsynced ? "ready" : status}
        facts={headerFacts}
        onRetry={retryChannels}
      />
      <div {...anatomyProps("div", {
        "data-scope": "space-nav",
        "data-part": "actions",
      })} >
        {/* Join requests as a key of the header: the dialects without a notice over the list
            (Horizon) show it, the rest hide it (spaces-channel.css). */}
        {canInvite && joinRequests > 0 && (
          <HubIconButton
            label={text.joinRequestsCount(joinRequests)}
            size="md"
            icon={<Inbox aria-hidden="true" />}
            badge={
              <HubBadge
                kind="count"
                tone="accent"
                emphasis="solid"
                size="xs"
                value={joinRequests}
              />
            }
            data-space-join-requests=""
            onClick={() => scopedJoinsStore.getState().openSheet(spaceId)}
          />
        )}
        {!canOpenSettings && spaceRelays !== null && spaceRelays.length > 0 && (
          <SpaceRelaysTip spaceId={spaceId} relays={spaceRelays} />
        )}
        {canInvite && (
          <HubIconButton
            label={text.invitePeople}
            size="md"
            icon={<UserPlus aria-hidden="true" />}
            onClick={openInvite}
          />
        )}
        {/* Invite, then the Space menu last, at the cover's top-right in every look (#159). */}
        {menuEntries.length > 0 && (
          <HubMenu
            label={name.length > 0 ? text.spaceMenu(name) : text.spaceMenuUnnamed}
            items={menuEntries}
            trigger={{ kind: "icon", icon: <ChevronDown aria-hidden="true" size={18} /> }}
          />
        )}
      </div>
    </div>
  );

  let nav: ReactNode = (
    <>
      {showKeysNeedUpdateBanner(space ?? null) && (
        <HubCallout tone="warning" className="space-keys-need-update" title={text.keysNeedUpdate} />
      )}
      {canInvite && <ScopedJoinRequestsNotice spaceId={spaceId} />}
      <ScopedHeldMessagesNotice count={heldCount} onReview={openHeldMessages} />
      <ScopedChannelSidebar
        accountId={accountId}
        spaceId={spaceId}
        entry={channelsEntry}
        activeChannelId={shownId}
        channelSettingsChannelId={settingsChannelId}
        actions={channelListActions}
        onOpenStage={openStage}
      />
    </>
  );

  const textChannel = channel !== null && channel.channelType === "text" ? channel : null;
  // A forum has the room header too (search, people, shared files), but no pins and no timeline.
  const forumChannel = channel !== null && channel.channelType === "forum" ? channel : null;
  const roomChannel = textChannel ?? forumChannel;
  // The room header's people icon is the one control for the context column on a channel page,
  // as in Discord; the shell's title-bar toggle leaves its slot empty there. A voice or app
  // channel has no room header, so the title-bar toggle keeps working as on every other page.
  useOwnContextToggle(!unsynced && channelHeaderOwnsContextToggle(channel?.channelType ?? null));
  const membersControlsId = contextColumn.mode === "overlay" ? "hub-shell-context-overlay" : "hub-shell-context";
  let stageHeader: ReactNode = null;
  if (roomChannel !== null) {
    stageHeader = (
      <ScopedChannelHeader
        key={roomChannel.channelId}
        spaceId={spaceId}
        channel={roomChannel}
        categoryName={categories.find((category) => category.categoryId === roomChannel.categoryId)?.name ?? null}
        membersOpen={membersShown}
        onToggleMembers={toggleMembers}
        membersControlsId={membersControlsId}
        pinsOpen={pinsShown}
        onTogglePins={togglePins}
        threadsOpen={threadsShown}
        onToggleThreads={textChannel === null ? undefined : toggleThreads}
        sharedOpen={sharedShown}
        onToggleShared={toggleShared}
        searchOpen={searchOpen}
        onSearchOpenChange={(open) => {
          if (open) setSearchOpenFor(roomChannel.channelId);
          else closeSearch();
        }}
        onSearchSubmitted={() => {
          cancelJumps();
          setPanel((current) =>
            current.kind === "search"
              ? current
              : { kind: "search", channelId: roomChannel.channelId, previous: current },
          );
        }}
        onEnterResults={() => focusFirstResult()}
        searchRef={searchRef}
      />
    );
  } else if (channelsPhase === "loading") {
    stageHeader = <ScopedChannelHeaderSkeleton />;
  }

  // The thread on screen: in the side column, or -- opened full size, and always on a phone -- in
  // the stage in place of the channel's own view.
  const threadPanel =
    panel.kind === "thread" && panel.channelId === shownId && roomChannel !== null ? panel : null;
  const threadIsFull = threadPanel !== null && (threadFull || isMobileRuntime());
  const threadMembers = membersEntry?.kind === "members" && membersEntry.status !== "loading" ? membersEntry.members : null;
  const threadRoles = rolesEntry?.kind === "roles" && rolesEntry.status !== "loading" ? rolesEntry.roles : null;
  const closeThread = () => {
    setThreadFull(false);
    if (threadIsFull) setPanel({ kind: "auto" });
    else closePanel();
  };
  const threadElement = (full: boolean): ReactNode =>
    threadPanel === null || roomChannel === null ? null : (
      <SpaceReplyJumpProvider
        value={(createOperationId) => {
          if (full) {
            setThreadFull(false);
            setPanel({ kind: "auto" });
          }
          return jumpToOperation(createOperationId);
        }}
      >
        <ScopedThreadPanel
          key={`${threadPanel.channelId}:${threadPanel.anchor}`}
          accountId={accountId}
          spaceId={spaceId}
          channel={roomChannel}
          channels={channels}
          anchor={threadPanel.anchor}
          initial={threadPanel.summary}
          created={threadPanel.created}
          localName={localName}
          contacts={contacts}
          ownerAccountId={space?.ownerAccountId ?? null}
          members={threadMembers}
          roles={threadRoles}
          canDeleteOthers={canDeleteOthers}
          canReact={channelCapabilities.react}
          canAttachFiles={channelCapabilities.attachFiles}
          canSendInThreads={channelCapabilities.sendInThreads}
          canManageExpressions={space?.permissions.includes("manage_expressions") ?? false}
          canManageChannels={canManageChannels}
          full={full}
          onToggleFull={() => setThreadFull((current) => !current)}
          onClose={closeThread}
          onOpenChannel={(nextChannelId) =>
            void navigate(buildSpaceChannelRoute(spaceId, nextChannelId), { state: productLocationState(accountId) })
          }
          composerRef={threadComposerRef}
        />
      </SpaceReplyJumpProvider>
    );
  const fullThread = threadIsFull ? threadElement(true) : null;

  // A notification's click asks for a thread: open it once this scene is on screen.
  const openRequest = useThreadOpenRequest(spaceId);
  useEffect(() => {
    if (!active || openRequest === null) return;
    clearThreadOpenRequest(openRequest);
    requestThread({ kind: "thread", channelId: openRequest.channelId, anchor: openRequest.anchor });
  }, [active, openRequest, requestThread]);
  // The thread on screen, so a notification for it stays quiet while the window is focused.
  const shownAnchor = threadPanel !== null && (threadIsFull || contextColumn.shown) ? threadPanel.anchor : null;
  useEffect(() => {
    if (!active || shownAnchor === null || shownId === null) return undefined;
    setShownThread({ spaceId, channelId: shownId, anchor: shownAnchor });
    return () => setShownThread(null);
  }, [active, shownAnchor, shownId, spaceId]);

  let stage: ReactNode = null;
  if (unsynced) {
    // The shared status layout (#184) takes the stage: the name is in the header above, the
    // animation and its one step line are centred, and the actions are the syncing Space's own.
    stageHeader = null;
    nav = null;
    stage = (
      <section
        data-scope="space-edge"
        data-part="root"
        data-kind="syncing"
        className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
      >
        <div data-scope="space-status" data-part="screen"
          className="hub-has-scope hub-scope-space-status hub-has-part hub-part-screen"
        >
          <HubStatusStage step={syncingEntry === null
            ? messages.shell.syncingSpace.step.connecting
            : messages.shell.syncingSpace.step[syncingEntry.state]} />
          {syncingEntry !== null && (
            <div data-scope="space-status" data-part="actions"
              className="hub-has-scope hub-scope-space-status hub-has-part hub-part-actions"
            >
              <SyncingSpaceActions entry={syncingEntry} name={name}
                onLeft={() => void navigate(productRoutePaths.spaces, {
                  replace: true,
                  state: productLocationState(accountId),
                })} />
            </div>
          )}
        </div>
      </section>
    );
  } else if (owedOnboarding !== null) {
    // The steps are the whole stage: no channel list, header or side column behind them.
    stageHeader = null;
    nav = null;
    stage = (
      <SpaceOnboardingStage
        spaceId={spaceId}
        spaceName={name}
        avatar={space?.avatar ?? null}
        onboarding={owedOnboarding}
        onChanged={onboardingStatus.refresh}
      />
    );
  } else if (onboardingLoading || channelsPhase === "loading") {
    stage = <ScopedChannelLoading />;
  } else if (channelsPhase === "error") {
    stage = (
      <ScopedSceneEmpty
        kind="channels-error"
        spaceId={spaceId}
        errorCode={channelsEntry?.errorCode ?? null}
        onCreateChannel={null}
      />
    );
  } else if (channelsPhase === "empty") {
    // "No channels yet" belongs to a Space this device actually holds: without a summary the
    // Space is not here to be empty, and without channels promised by that summary it is not
    // waiting on a missing read either.
    stage = space === null ? (
      <ScopedSceneEmpty
        kind="channel-missing"
        spaceId={spaceId}
        errorCode={null}
        onCreateChannel={null}
      />
    ) : (
      <ScopedSceneEmpty
        kind="no-channels"
        spaceId={spaceId}
        errorCode={null}
        onCreateChannel={canManageChannels ? createChannel : null}
      />
    );
  } else if (channel !== null && channel.channelType === "app") {
    // Webxdc S6: an app room opens straight into its app. Its chat (#214, 4.8) is the text
    // channel it names, shown beside the running Yapp; none when a channel manager turned it off.
    const appChat = channel.chatChannelId === undefined
      ? null
      : (channels.find((candidate) => candidate.channelId === channel.chatChannelId) ?? null);
    stage = (
      <WebxdcAppRoom
        key={channel.channelId}
        roomId={spaceId}
        channelId={channel.channelId}
        channelName={channel.name}
        selfName={scopedAuthor(accountId, naming).name}
        nameOf={(member) => scopedAuthor(member, naming).name}
        version={messagesEntry}
        chat={appChat === null ? null : (
          <CallChat accountId={accountId} spaceId={spaceId} spaceName={name} place={place}
            channel={appChat} localName={localName} contacts={contacts}
            ownerAccountId={space?.ownerAccountId ?? null}
            members={membersEntry?.kind === "members" ? membersEntry.members : null}
            roles={rolesEntry?.kind === "roles" ? rolesEntry.roles : null}
            canDeleteOthers={canDeleteOthers} spacePermissions={permissions} />
        )}
      />
    );
  } else if (channel !== null && channel.channelType === "voice") {
    // The stage stays across a join (focus, Invite and Chat with it); in the call it shows the
    // call and its chat.
    const call = inVoice ? <div className="call-chat-layout"><CallSurface />
      {callChat && <CallChat accountId={accountId} spaceId={spaceId} spaceName={name} place={place}
        channel={callChat} localName={localName} contacts={contacts}
        ownerAccountId={space?.ownerAccountId ?? null}
        members={membersEntry?.kind === "members" ? membersEntry.members : null}
        roles={rolesEntry?.kind === "roles" ? rolesEntry.roles : null}
        canDeleteOthers={canDeleteOthers} spacePermissions={permissions} />}
    </div> : null;
    const canStream = channelCapabilities.stream && channel.mode !== "read_only";
    const onInvite = canInvite ? openInvite : null;
    stage = !active ? null : isMobileRuntime() ? (
      <Suspense fallback={<HubLoading size="panel" label={messages.common.loading} />}>
        <LazyMobileVoiceView accountId={accountId} spaceId={spaceId} channelId={channel.channelId}
          channelName={channel.name} canStream={canStream} onInvite={onInvite} call={call} />
      </Suspense>
    ) : (
      <ScopedVoiceStage
        accountId={accountId}
        spaceId={spaceId}
        channelId={channel.channelId}
        canStream={canStream}
        call={call}
      />
    );
  } else if (forumChannel !== null) {
    stage = fullThread !== null ? fullThread : (
      <ScopedForumView
        key={forumChannel.channelId}
        spaceId={spaceId}
        channel={forumChannel}
        naming={naming}
        canCreate={channelCapabilities.createThreads}
      />
    );
  } else if (textChannel !== null) {
    // A reply's quoted line jumps to the message it answers through this scene's jump (T20).
    stage = fullThread !== null ? fullThread : (
      <SpaceReplyJumpProvider value={jumpToOperation}>
        <ScopedChannelView
          key={textChannel.channelId}
          accountId={accountId}
          spaceId={spaceId}
          spaceName={name}
          place={place}
          channel={textChannel}
          channels={channels}
          entry={messagesEntry}
          localName={localName}
          contacts={contacts}
          ownerAccountId={space?.ownerAccountId ?? null}
          members={membersEntry?.kind === "members" && membersEntry.status !== "loading" ? membersEntry.members : null}
          roles={rolesEntry?.kind === "roles" && rolesEntry.status !== "loading" ? rolesEntry.roles : null}
          canDeleteOthers={canDeleteOthers}
          canPin={channelCapabilities.pin}
          canAttachFiles={channelCapabilities.attachFiles}
          canManageExpressions={space?.permissions.includes("manage_expressions") ?? false}
          canManageChannels={canManageChannels}
          canReact={channelCapabilities.react}
          highlightId={highlight?.channelId === textChannel.channelId ? highlight.messageId : null}
          onHighlightEnd={endHighlight}
          composerRef={composerRef}
        />
      </SpaceReplyJumpProvider>
    );
  } else if (shownId !== null) {
    stage = <ScopedSceneEmpty kind="channel-missing" spaceId={spaceId} errorCode={null} onCreateChannel={null} />;
  } else {
    stage = (
      <ScopedSceneEmpty
        kind="pick-channel"
        spaceId={spaceId}
        errorCode={null}
        onCreateChannel={canManageChannels ? createChannel : null}
      />
    );
  }

  let context: SceneContextPresentation | null = null;
  switch (resolved) {
    case "members":
      context = {
        title: text.memberPanelTitle,
        node: !panelWanted ? null : (
          <ScopedMemberPanel
            spaceId={spaceId}
            isOwner={isOwner}
            isAdmin={isAdmin}
            permissions={permissions}
            entry={membersEntry}
            moderationEntry={moderationEntry}
            rolesEntry={rolesEntry}
            contacts={contacts}
            onSnapshot={onSnapshot}
            onClose={closePanel}
          />
        ),
      };
      break;
    case "settings":
      if (space !== null && canOpenSettings) {
        context = {
          title: text.settingsPanelTitle,
          node: (
            <ScopedSpaceSettingsPanel
              spaceId={spaceId}
              spaceName={space.name}
              avatar={space.avatar}
              ownerAccountId={space.ownerAccountId}
              isOwner={isOwner}
              isAdmin={isAdmin}
              permissions={permissions}
              channels={channels}
              categories={categories}
              requestsEntry={requestsEntry}
              rolesEntry={rolesEntry}
              membersEntry={membersEntry}
              initialSection={panel.kind === "settings" ? panel.section : undefined}
              onClose={() => setPanel({ kind: "auto" })}
            />
          ),
        };
      }
      break;
    case "search":
      if (roomChannel !== null) {
        context = {
          title: text.searchResultsTitle(roomChannel.name),
          titleName: roomChannel.name,
          node: (
            <ScopedChannelSearchPanel
              spaceId={spaceId}
              channelId={roomChannel.channelId}
              channelName={roomChannel.name}
              naming={naming}
              onClose={closeSearch}
              onJump={jumpToMessage}
              onReturnToField={() => searchRef.current?.focus()}
            />
          ),
        };
      }
      break;
    case "pins":
      if (textChannel !== null) {
        context = {
          title: text.pinnedPanelTitle(textChannel.name),
          titleName: textChannel.name,
          node: (
            <ScopedPinnedPanel
              key={textChannel.channelId}
              spaceId={spaceId}
              channelId={textChannel.channelId}
              channelName={textChannel.name}
              pinnedCount={textChannel.pinnedCount}
              naming={naming}
              onClose={closePanel}
              onJump={jumpToMessage}
            />
          ),
        };
      }
      break;
    case "shared":
      if (roomChannel !== null) {
        context = {
          title: messages.sharedContent.titleChannel(roomChannel.name),
          titleName: roomChannel.name,
          node: (
            <ScopedSharedContent
              key={roomChannel.channelId}
              spaceId={spaceId}
              channelId={roomChannel.channelId}
              channelName={roomChannel.name}
              naming={naming}
              signal={sharedSignal}
              onShow={jumpToOperation}
              onBack={() => setPanel({ kind: "auto" })}
            />
          ),
        };
      }
      break;
    case "threads":
      if (textChannel !== null) {
        context = {
          title: messages.threads.threadsTitle,
          titleName: textChannel.name,
          node: (
            <ScopedThreadsList
              key={textChannel.channelId}
              spaceId={spaceId}
              channelId={textChannel.channelId}
              channelName={textChannel.name}
              naming={naming}
              canCreate={channelCapabilities.createThreads}
              onNewThread={() => setNewThreadOpen(true)}
              onOpen={(thread) =>
                requestThread({ kind: "thread", channelId: thread.channelId, anchor: thread.anchor, summary: thread })
              }
            />
          ),
        };
      }
      break;
    case "thread":
      // Full size gives the stage the thread and leaves the column nothing to show.
      if (threadPanel !== null && !threadIsFull) {
        context = { title: messages.threads.threadPanelTitle, node: threadElement(false) };
      }
      break;
    case "voice":
    case "none":
      break;
  }
  if (unsynced || owedOnboarding !== null) context = null;

  const settingsTarget = settingsChannelId === null ? undefined : channels.find((candidate) => candidate.channelId === settingsChannelId);
  const dialogs = (
    <>
      {settingsChannelId !== null && (
        <ScopedChannelSettingsPanel
          key={settingsChannelId}
          spaceId={spaceId}
          channelId={settingsChannelId}
          channelName={settingsTarget?.name ?? ""}
          channelIcon={settingsTarget?.icon ?? null}
          channelCover={settingsTarget?.cover ?? null}
          channelType={settingsTarget?.channelType ?? null}
          accessEntry={accessEntry}
          categoryName={categories.find((category) => category.categoryId === settingsTarget?.categoryId)?.name ?? null}
          permissionsEntry={settingsPermissionsEntry}
          canEditPermissions={canEditPermissions}
          membersEntry={membersEntry}
          rolesEntry={rolesEntry}
          onClose={() => setSettingsChannel(null)}
        />
      )}
      {canManageChannels && (
        <>
          <ScopedCreateChannelDialog
            accountId={accountId}
            spaceId={spaceId}
            open={createChannelOpen}
            initialCategoryId={createChannelCategory}
            canInstallApps={scopedMayInstallApps(space)}
            onClose={() => setCreateChannelOpen(false)}
          />
          <ScopedCreateCategoryPrompt
            spaceId={spaceId}
            open={createCategoryOpen}
            onClose={() => setCreateCategoryOpen(false)}
          />
        </>
      )}
      {roomChannel !== null && (
        <>
          <ScopedThreadNameDialog
            open={nameFor !== null}
            mode="create"
            initialTitle={defaultThreadTitle(
              nameFor?.message.content.kind === "available" ? nameFor.message.content.text : null,
            )}
            onClose={() => setNameFor(null)}
            onSubmit={async (title) => {
              if (nameFor === null) return { ok: false, message: messages.threads.threadActionFailed };
              try {
                await scopedCreateThread(spaceId, nameFor.channelId, nameFor.message.createOperationId, title);
              } catch (error) {
                return { ok: false, message: text.errorMessage(commandErrorCode(error)) };
              }
              setNameFor(null);
              requestThread({ kind: "thread", channelId: nameFor.channelId, anchor: nameFor.message.createOperationId, created: true });
              return { ok: true };
            }}
          />
          <ScopedNewThreadDialog
            open={newThreadOpen}
            mode="thread"
            spaceId={spaceId}
            channelId={roomChannel.channelId}
            forumTags={null}
            onClose={() => setNewThreadOpen(false)}
            onStarted={(started) =>
              requestThread({ kind: "thread", channelId: roomChannel.channelId, anchor: started.anchor, created: true })
            }
          />
        </>
      )}
      <SpaceBackdropDialog
        spaceId={spaceId}
        spaceName={name}
        open={backdropOpen}
        onClose={() => setBackdropOpen(false)}
      />
      {canInvite && (
        <SceneInvite
          ref={invite}
          spaceId={spaceId}
          spaceName={name}
          canManageSpace={capabilities.manageSpace}
          contacts={contacts}
        />
      )}
    </>
  );

  const voiceSession =
    active && resolved === "voice" && channel !== null ? (
      <ScopedVoiceSession accountId={accountId} spaceId={spaceId} channelId={channel.channelId} />
    ) : null;
  const ownershipNotice =
    ownershipOffer !== null && space?.ownerAccountId != null ? (
      <ScopedOwnershipOfferNotice
        spaceId={spaceId}
        spaceName={name}
        ownerName={ownershipOwnerName}
        offer={ownershipOffer}
      />
    ) : null;

  if (hosts === null) {
    // No shell (tests, galleries): the slots' inline fallbacks.
    if (!active) return null;
    return (
      <ThreadActionsProvider value={threadActions}>
      <SidebarThreadsProvider spaceId={spaceId}>
      <div {...anatomyProps("div", {
        "data-scope": "space-scene",
        "data-part": "root",
      })} >
        <NavSlot label={name} header={navHeader}>
          {nav}
        </NavSlot>
        <StageHeaderSlot>{stageHeader}</StageHeaderSlot>
        <StageNoticeSlot>{ownershipNotice}</StageNoticeSlot>
        {stage}
        {context !== null && <ContextSlot title={context.title} titleName={context.titleName}>{context.node}</ContextSlot>}
        {voiceSession}
        {dialogs}
      </div>
      </SidebarThreadsProvider>
      </ThreadActionsProvider>
    );
  }

  // The adopting slots come first: their hosts are in place before the
  // content's layout effects run (a revealed timeline restores its offset).
  return (
    <ThreadActionsProvider value={threadActions}>
    <SidebarThreadsProvider spaceId={spaceId}>
      <ScenePresentation>
      {active && (
        <>
          <NavSlot label={name} header={<Adopt region="navHeader" />}>
            <Adopt region="nav" />
          </NavSlot>
          <StageHeaderSlot>
            <Adopt region="stageHeader" />
          </StageHeaderSlot>
          <StageNoticeSlot>{ownershipNotice}</StageNoticeSlot>
          {sceneOwner?.stage !== null && sceneOwner?.stage !== undefined &&
            createPortal(<Adopt region="stage" />, sceneOwner.stage)}
          {context !== null && (
            <ContextSlot title={context.title} titleName={context.titleName}>
              <Adopt region="context" />
            </ContextSlot>
          )}
        </>
      )}
      {createPortal(navHeader, hosts.navHeader)}
      {createPortal(nav, hosts.nav)}
      {createPortal(stageHeader, hosts.stageHeader)}
      {createPortal(stage, hosts.stage)}
      {context !== null && createPortal(context.node, hosts.context)}
      </ScenePresentation>
      {active && voiceSession}
      {active && dialogs}
    </SidebarThreadsProvider>
    </ThreadActionsProvider>
  );

  function focusFirstResult() {
    const first = (hosts?.context ?? document).querySelector<HTMLElement>(
      '[data-scope="space-search-result"][data-part="row"]',
    );
    first?.focus();
  }
});

/**
 * A Space's scene, with the looks of the Space's members' names (their roles' colours and
 * badges, test round 1, T10) in reach of everything it draws -- the voice rows of the channel
 * list and the stage, the rows of a search and of the pinned list -- wherever those regions are
 * hosted.
 */
export const SpaceScene = memo(function SpaceScene(props: SpaceSceneProps) {
  return (
    <ScopedMemberLooksProvider accountId={props.accountId} spaceId={props.spaceId}>
      <SpaceSceneBody {...props} />
    </ScopedMemberLooksProvider>
  );
});
