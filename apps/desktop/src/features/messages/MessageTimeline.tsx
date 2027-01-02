import { recordRecentEmoji } from "../composer/emojiModel";
import { packPalette } from "../../shared/theme/packRegistry";
import { UpdateYappersButton } from "../updates/UpdateYappersButton";
import { useAppearance } from "../../shared/theme/useAppearance";
import { fnv1a32 } from "../../shared/ui/art/seed";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import { localDayKey } from "../../shared/ui/composite/messageGrouping";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { AiSentMarker } from "./AiSentMarker";
import { FriendCopyMarker } from "./FriendCopyMarker";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { DmCallLine } from "./calls/DmCallLine";
import { DmPinLine } from "./DmPinLine";
import { isPinLineGroup, mergePinLines, pinLinesOf, pinMenuLabel } from "./pinTimeline";
import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { DmMessageEditor } from "./DmMessageEditor";
import { isPlaceholderLineGroup, mergePlaceholderLines } from "./placeholderTimeline";
import { askDiscardSend } from "../composer/discardSend";
import { directReplyOf, isReplyKey } from "../composer/replyModel";
import { composerReplies, useCanReply } from "../composer/replyStore";
import { dmSendRetryable } from "./dmAttachmentModel";
import { DmAttachmentView } from "./DmAttachmentView";
import { renderAttachments } from "../../shared/ui/viewer/AttachmentGrid";
import { posterPairs } from "../../shared/ui/viewer/senderPoster";
import { DmStickerView } from "./DmStickerView";
import { openPersonProfile } from "../profile/PersonProfileModal";
import { usePersonProfileHost } from "../profile/PersonProfileHost";
import { DmPendingFiles } from "./DmPendingFiles";
import { MentionEnvironmentProvider } from "../messageBody/mentionEnvironment";
import { DmReplyQuote } from "../messageBody/ReplyQuote";
import { GifCard } from "../expressions/GifCard";
import { useMessageBody } from "../messageBody/useMessageBody";
import { PinnedMarker } from "../../shared/ui/composite/PinnedMarker";
import { pinDirectMessage } from "../../bridge/backend";
import { isEmojiOnlyMessage } from "./messagePresentation";
import { pendingDirectTick } from "./directDeliveryState";
import { directSendKey, directSendQueue, useDirectPendingStatus } from "./directSendQueue";
import { highestIncomingArchiveSequence } from "./messagesModel";
import { MessageInfoDialog } from "./MessageInfoDialog";
import { selectedMessageText, withSelectedTextCopy } from "./messageSelectionMenu";
import {
  mobileMenuRowOrigin,
  MobileEmojiSheet,
  type MobileSheetOrigin,
} from "../../mobile/MobileEmojiSheet";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useReadingObscured } from "../../shared/ui/overlay/useReadingObscured";
import { useNavigate } from "react-router";
import { LayoutGrid , Square } from "lucide-react";
import { openWorkspaceSource } from "../workspaces/openWorkspaceSource";
import { showDmMessage } from "./dmJump";
import { Ban, Copy, Forward, Info, Pencil, Pin, PinOff, Reply, RotateCcw, SmilePlus, Trash2 } from "lucide-react";
import { ForwardedMarker } from "../../shared/ui/composite/ForwardedMarker";
import { attachmentMenuAt, withAttachmentMenu } from "../../shared/ui/viewer/attachmentMenu";
import { forwardPayload, type ForwardFile } from "../forward/forwardModel";
import { startForward } from "../forward/forwardStart";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type MutableRefObject,
  type ReactNode,
} from "react";

import { windowAttention } from "../../app/notifications/windowAttention";
import { conversationKey, conversationStore } from "./conversationStore";
import {
  commandErrorCode,
  deleteDirectMessage,
  setDirectMessageReaction,
  type MessageDeliverySnapshot,
  type ConversationMessageSnapshot,
  type ConversationPlaceholderSnapshot,
  type DmAttachmentSnapshot,
  type PacketDeliveryResponse,
} from "../../bridge/backend";
import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import { ScopedReactionBar } from "../scopedSpaces/ScopedReactionBar";
import { PollCard, directPollVoters } from "../messageBody/PollCard";
import { withPollCard } from "../messageBody/pollBody";
import { endDirectPoll, setDirectPollVote } from "../../bridge/backend";
import { ScopedReactionPicker } from "../scopedSpaces/ScopedReactionPicker";
import {
  DM_REACTION_DEBOUNCE_MS,
  applyPendingReactions,
  changedReactions,
  sendReactionToggles,
  type PendingReaction,
} from "./dmReactionDebounce";
import type { ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";
import type { DmCallLogEntry } from "../../bridge/dmCallsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import {
  HubTimeline,
  type OlderStatus,
  type TimelineGroupInfo,
} from "../../shared/ui/composite/HubTimeline";
import type { NewestAction } from "../../shared/ui/composite/timeline/TimelinePosition";
import { TimelineStartDivider } from "../../shared/ui/composite/timeline/TimelineParts";
import { HubMessageRow, type MessageRowContent } from "../../shared/ui/composite/HubMessageRow";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { HubToolbar, type HubToolbarItem } from "../../shared/ui/primitive/HubToolbar";
import { scopedDayDetail, scopedDayDetailFormat } from "../scopedSpaces/scopedTimelineAdapter";
import {
  isCallLineGroup,
  isLineGroup,
  mergeCallLines,
  type DirectTimelineGroup,
} from "./calls/callTimeline";
import { DeliveryIndicator, useDeliveryActions, type DeliveryActions } from "./DeliveryIndicator";
import { BotBadge } from "../people/BotBadge";
import { WebxdcCard, webxdcDisplayName } from "../webxdc/WebxdcCard";
import { bringBackMenuEntry, bringBackToolbarItem, useBringBack } from "../webxdc/yappBringBackUi";
import { useSaveYappMenuEntry } from "../webxdc/SaveYappAction";
import { instanceForMessage, useWebxdcConversation, useWebxdcStore } from "../webxdc/webxdcStore";
import {
  dayDividerFormat,
  dayDividerLabel,
  directDeliveryViews,
  directMessageKey,
  firstUnreadKey,
  groupDirectMessages,
  groupKeyOf,
  indexActivity,
  messageTimeFormat,
  stabilizeGroups,
  type DirectDeliveryView,
  type DirectMessageGroup,
} from "./messagesTimelineAdapter";

const NO_REACTIONS: readonly ScopedReaction[] = [];
const NO_PENDING: ReadonlyMap<string, PendingReaction> = new Map();
const NO_CALLS: readonly DmCallLogEntry[] = [];
const NO_PLACEHOLDERS: readonly ConversationPlaceholderSnapshot[] = [];

export interface MessageTimelineProps {
  /** The conversation (`conversationKey`): a new one resets the "New messages" divider. */
  scopeKey: string;
  /** The reader's account. */
  accountId: string;
  /** The reader's own name, as their messages are signed. */
  selfName: string;
  /**
   * `friend`: the peer is an accepted friend (the photo auto-download policy). `bot`: the peer's
   * card declares it automated, so its messages carry a BOT badge by its name; `ai`: an AI model
   * operates that bot, an AI badge follows.
   */
  peer: { accountId: string; name: string; friend?: boolean; bot?: boolean; ai?: boolean };
  /** Newest first, as the conversation store holds them. */
  messages: readonly ConversationMessageSnapshot[];
  /** The reader's sends the conversation does not hold yet, oldest first (`pendingDirectMessage`). */
  pending: readonly ConversationMessageSnapshot[];
  /** Confirmed delivery ids to the local ids their pending rows had: the rows keep their keys. */
  rowKeys: ReadonlyMap<string, string>;
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  readThroughCreatedAtMs?: number | null;
  olderStatus: OlderStatus;
  olderErrorCode: string | null;
  onLoadOlder(): void | Promise<boolean>;
  newerStatus?: OlderStatus;
  onLoadNewer?(): void | Promise<boolean>;
  onJumpToNewest?(): Promise<boolean>;
  followRequest?: NewestAction;
  subscribeToSendConfirmation?(listener: () => void): () => void;
  /** The reader reached the newest message while the window was visible: mark through this incoming message. */
  onVisibleIncoming(archiveSeq: string): void;
  sendResponses: Record<string, PacketDeliveryResponse>;
  activityItems: readonly MessageDeliverySnapshot[];
  /** A delivery action ran: the projection refreshes. */
  onDeliveryChanged(): void;
  /** This device's finished calls with the peer, oldest first: each is a line in the timeline. */
  calls?: readonly DmCallLogEntry[];
  /** The peer's DMs that need a newer Yappers, oldest written first: each is a line. */
  placeholders?: readonly ConversationPlaceholderSnapshot[];
  /** A DM to scroll to and highlight for two seconds ("Show in chat"), by delivery id. */
  highlightKey?: string | null;
  /** The highlight of `deliveryId` ended: the owner clears it. */
  onHighlightEnd?(deliveryId: string): void;
}

// ---------------------------------------------------------------------------
// Delivery views: every own message's tick, published to the rows so a
// refreshed projection re-renders only the rows whose tick changed.

interface DeliveryViewStore {
  get(deliveryId: string): DirectDeliveryView | undefined;
  /** Takes the new views during render (no notification); unchanged views keep their object. */
  replace(views: ReadonlyMap<string, DirectDeliveryView>): void;
  /** Tells the subscribed rows after the commit. */
  notify(): void;
  subscribe(listener: () => void): () => void;
}

function createDeliveryViewStore(): DeliveryViewStore {
  let current = new Map<string, DirectDeliveryView>();
  const listeners = new Set<() => void>();
  return {
    get: (deliveryId) => current.get(deliveryId),
    replace(views) {
      const next = new Map<string, DirectDeliveryView>();
      for (const [id, view] of views) {
        const before = current.get(id);
        next.set(
          id,
          before !== undefined &&
            before.tick === view.tick &&
            before.label === view.label &&
            before.actionable === view.actionable &&
            before.resendable === view.resendable
            ? before
            : view,
        );
      }
      current = next;
    },
    notify() {
      for (const listener of listeners) listener();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

/**
 * A direct conversation over P1E's `HubTimeline` (design-system 6.46,
 * 10.9), inside the shared chat surface so every look draws it exactly as
 * its Space channel: the timeline owns scrolling, older pages, anchoring,
 * the date and "New messages" dividers, the jump pill, windowing and
 * arrivals; this renders each group with the author's person colour, the
 * look's tick placement, Retry and Cancel on the reader's own messages that
 * can still be acted on, and the Space invitation card for a bare Space
 * link. Reading marks only while the window is visible.
 */
export function MessageTimeline({
  scopeKey,
  accountId,
  selfName,
  peer,
  messages: history,
  pending,
  rowKeys,
  nextBeforeSeq,
  readThroughSeq,
  readThroughCreatedAtMs = null,
  olderStatus,
  olderErrorCode,
  onLoadOlder,
  newerStatus,
  onLoadNewer,
  onJumpToNewest,
  followRequest,
  subscribeToSendConfirmation,
  onVisibleIncoming,
  sendResponses,
  activityItems,
  onDeliveryChanged,
  calls = NO_CALLS,
  placeholders = NO_PLACEHOLDERS,
  highlightKey = null,
  onHighlightEnd,
}: MessageTimelineProps) {
  const { localeTag, messages } = useI18n();
  useWebxdcConversation(peer.accountId, history);
  const personProfile = usePersonProfileHost();
  const openAuthor = useCallback(
    (peerAccountId: string, anchor?: HTMLElement | null) => {
      if (personProfile !== null) personProfile(peerAccountId, anchor);
      else openPersonProfile(peerAccountId);
    },
    [personProfile],
  );
  const text = messages.messages;
  const { effective } = useAppearance();
  const people = packPalette(effective.look).people;
  const personColor = useCallback(
    (accountKey: string) => people[fnv1a32(accountKey) % people.length]?.ink,
    [people],
  );

  // The divider marks what was unread when this conversation opened and
  // stays for the visit, as in a Space channel.
  const [divider, setDivider] = useState(() => ({
    scopeKey,
    key: firstUnreadKey(history, readThroughSeq, readThroughCreatedAtMs),
  }));
  if (divider.scopeKey !== scopeKey) {
    setDivider({ scopeKey, key: firstUnreadKey(history, readThroughSeq, readThroughCreatedAtMs) });
  }
  const unreadKey = divider.scopeKey === scopeKey ? divider.key : null;

  // The pending rows at the newest end; a confirmed send keeps its pending row's key.
  const newestFirst = useMemo(
    () => (pending.length === 0 ? history : [...[...pending].reverse(), ...history]),
    [history, pending],
  );
  const previousGroups = useRef<DirectMessageGroup[]>([]);
  const groups = useMemo(() => {
    const grouped = groupDirectMessages(newestFirst, unreadKey).map((group) => {
      const alias = rowKeys.get(group.key);
      return alias === undefined ? group : { ...group, key: alias };
    });
    const next = stabilizeGroups(previousGroups.current, grouped);
    previousGroups.current = next;
    return next;
  }, [newestFirst, rowKeys, unreadKey]);
  // The calls', pins' and parked DMs' lines among them, once the history reaches back to where
  // they happened.
  const pinLines = useMemo(() => pinLinesOf(history), [history]);
  const timelineGroups = useMemo(
    () =>
      mergePinLines(
        mergePlaceholderLines(
          mergeCallLines(groups, calls, nextBeforeSeq !== null),
          placeholders,
          nextBeforeSeq !== null,
        ),
        pinLines,
        nextBeforeSeq !== null,
      ),
    [groups, calls, pinLines, placeholders, nextBeforeSeq],
  );
  // Read while rendering rows (the groups change whenever these do).
  const pendingIds = useMemo(() => new Set(pending.map(directMessageKey)), [pending]);
  const rows = useRef({ pendingIds, rowKeys });
  rows.current = { pendingIds, rowKeys };

  const [deliveryStore] = useState(createDeliveryViewStore);
  const activityIndex = useMemo(() => indexActivity(activityItems), [activityItems]);
  const views = useMemo(
    () => directDeliveryViews(history, sendResponses, activityIndex),
    [activityIndex, history, sendResponses],
  );
  // Published during render so this pass's rows read it; the rows that skip
  // the pass (memoised) hear about it after the commit.
  deliveryStore.replace(views);
  useLayoutEffect(() => deliveryStore.notify(), [deliveryStore, views]);

  const timeFormat = useMemo(() => messageTimeFormat(localeTag), [localeTag]);
  const dayFormat = useMemo(() => dayDividerFormat(localeTag), [localeTag]);
  const dayDetailFormat = useMemo(() => scopedDayDetailFormat(localeTag), [localeTag]);

  const renderMessageGroup = useCallback(
    (group: DirectMessageGroup, info: TimelineGroupInfo) => {
      const seed = group.own ? accountId : peer.accountId;
      const name = group.own ? selfName : peer.name;
      return (
        <div
          data-scope="messages-timeline"
          data-part="group"
          style={{ "--person-color": personColor(seed) } as CSSProperties}
          className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-group"
        >
          <HubMessageGroup
            author={{ name, seed, badge: !group.own && peer.bot === true ? <BotBadge ai={peer.ai === true} /> : undefined }}
            time={{
              label: timeFormat.format(group.startedAtMs),
              dateTime: new Date(group.startedAtMs).toISOString(),
            }}
            own={group.own}
            onOpenAuthor={(anchor) => openAuthor(seed, anchor)}
          >
            {group.messages.map((message) => (
              <DirectMessageRow
                key={rows.current.rowKeys.get(message.deliveryId) ?? message.deliveryId}
                pendingId={
                  rows.current.pendingIds.has(message.deliveryId) ? message.deliveryId : null
                }
                accountId={accountId}
                message={message}
                selfName={selfName}
                peerName={peer.name}
                peerFriend={peer.friend !== false}
                timeLabel={timeFormat.format(message.createdAtMs)}
                highlighted={info.highlightedKey === directMessageKey(message)}
                deliveryStore={deliveryStore}
                onDeliveryChanged={onDeliveryChanged}
              />
            ))}
          </HubMessageGroup>
        </div>
      );
    },
    [
      accountId,
      deliveryStore,
      openAuthor,
      onDeliveryChanged,
      peer.accountId,
      peer.name,
      personColor,
      selfName,
      timeFormat,
    ],
  );

  const renderGroup = useCallback(
    (group: DirectTimelineGroup, info: TimelineGroupInfo) =>
      isCallLineGroup(group) ? (
        <DmCallLine entry={group.call} timeLabel={timeFormat.format(group.startedAtMs)} />
      ) : isPinLineGroup(group) ? (
        <DmPinLine
          label={text.pinTimeline(group.pinnedByMe ? selfName : peer.name)}
          atMs={group.startedAtMs}
          timeLabel={timeFormat.format(group.startedAtMs)}
        />
      ) : isPlaceholderLineGroup(group) ? (
        <PlaceholderLine
          createdAtMs={group.startedAtMs}
          timeLabel={timeFormat.format(group.startedAtMs)}
          label={text.needsNewerVersion}
        />
      ) : (
        renderMessageGroup(group, info)
      ),
    [peer.name, renderMessageGroup, selfName, text.needsNewerVersion, text.pinTimeline, timeFormat],
  );

  // As in a channel: the label, and beside "Today" or "Yesterday" the date written out (where the look shows it).
  const dayOf = useCallback(
    (group: DirectTimelineGroup) => {
      const now = Date.now();
      const detail = scopedDayDetail(group.startedAtMs, now, dayDetailFormat);
      return {
        key: localDayKey(group.startedAtMs),
        label: dayDividerLabel(group.startedAtMs, now, dayFormat, {
          today: text.today,
          yesterday: text.yesterday,
        }),
        ...(detail === null ? {} : { detail }),
      };
    },
    [dayDetailFormat, dayFormat, text.today, text.yesterday],
  );

  // Reading marks only while the reader looks at the window (focused and
  // visible); reaching the newest while minimised, in the background or
  // hidden marks as soon as the reader comes back.
  const readingObscured = useReadingObscured();
  const latest = useRef({ history, onVisibleIncoming, readingObscured });
  latest.current = { history, onVisibleIncoming, readingObscured };
  const reachedWhileAway = useRef(false);
  const markNewest = useCallback(() => {
    const archiveSeq = highestIncomingArchiveSequence(latest.current.history);
    if (archiveSeq !== null) latest.current.onVisibleIncoming(archiveSeq);
  }, []);
  const reachNewest = useCallback(() => {
    if (latest.current.readingObscured || !windowAttention.attended()) {
      reachedWhileAway.current = true;
      return;
    }
    reachedWhileAway.current = false;
    markNewest();
  }, [markNewest]);
  useEffect(() => {
    if (readingObscured || !windowAttention.attended() || !reachedWhileAway.current) return;
    reachedWhileAway.current = false;
    markNewest();
  }, [readingObscured, markNewest]);
  useEffect(
    () =>
      windowAttention.onAttended(() => {
        if (latest.current.readingObscured || !reachedWhileAway.current) return;
        reachedWhileAway.current = false;
        markNewest();
      }),
    [markNewest],
  );

  const announce = useCallback(
    (group: DirectTimelineGroup) => {
      if (isLineGroup(group)) return undefined;
      const message = group.messages[group.messages.length - 1];
      const body = message?.text.trim() ?? "";
      return body === "" ? undefined : text.newMessageAnnouncement(peer.name, body);
    },
    [peer.name, text],
  );

  // One object per label: the divider's group keeps its memo through the timeline's renders.
  const newDivider = useMemo(() => ({ label: text.newMessagesDivider, read: false }), [text.newMessagesDivider]);

  // The reader's top row: stale DMs there are read again after a change (audit FE-01).
  const readerRow = useCallback(
    (deliveryId: string | null) =>
      conversationQueryAdapter.noteReader(accountId, peer.accountId, deliveryId),
    [accountId, peer.accountId],
  );

  // The two people a "@name" can name here, and the reader's own name (a message that mentions it
  // is tinted).
  const mentionNames = useMemo(() => [selfName, peer.name], [peer.name, selfName]);
  const mentionSelf = useMemo(() => [selfName], [selfName]);
  const mentionMemberName = useCallback(
    (id: string) => (id === accountId ? selfName : id === peer.accountId ? peer.name : undefined),
    [accountId, peer.accountId, peer.name, selfName],
  );

  return (
    <MentionEnvironmentProvider names={mentionNames} selfNames={mentionSelf}
      memberName={mentionMemberName} onOpenMember={openAuthor}>
      <HubTimeline key={scopeKey} scrollScope={scopeKey}
        groups={timelineGroups}
        groupKey={groupKey}
        renderGroup={renderGroup}
        head={newestFirst.length === 0 ? (
          <ConversationStart peer={peer} />
        ) : (
          <TimelineStartDivider name={peer.name} phrase={() => messages.messages.conversationStartDivider} />
        )}
        hasOlder={nextBeforeSeq !== null}
        olderStatus={olderStatus}
        onLoadOlder={onLoadOlder}
        hasNewer={onLoadNewer !== undefined}
        newerStatus={newerStatus}
        onLoadNewer={onLoadNewer}
        newerCopy={{
          loading: messages.scopedSpaces.loadingNewer,
          failed: messages.scopedSpaces.newerFailed,
          retry: messages.scopedSpaces.retry,
        }}
        onJumpToNewest={onJumpToNewest}
        followRequest={followRequest}
        subscribeToSendConfirmation={subscribeToSendConfirmation}
        onReachNewest={reachNewest}
        jumpLabel={text.jumpToNew}
        newDividerKey={groupKeyOf(groups, unreadKey)}
        newDivider={newDivider}
        label={text.timelineLabel(peer.name)}
        messageCount={messageCount}
        messageKeys={messageKeys}
        isOwn={isOwn}
        dayOf={dayOf}
        olderCopy={{
          loading: text.loadingOlder,
          failed: text.olderFailed(olderErrorCode ?? "message_history_failed"),
          retry: text.retryOlder,
        }}
        announce={announce}
        highlightKey={highlightKey}
        onHighlightEnd={onHighlightEnd}
        onReaderRow={readerRow}
      />
    </MentionEnvironmentProvider>
  );
}

function groupKey(group: DirectTimelineGroup): string {
  return group.key;
}

// A call's or a parked DM's line is no message: it never counts as one that arrived, or as the
// reader's own.
function messageCount(group: DirectTimelineGroup): number {
  return isLineGroup(group) ? 0 : group.messages.length;
}

function messageKeys(group: DirectTimelineGroup): readonly string[] {
  return isLineGroup(group) ? [] : group.messages.map(directMessageKey);
}

function isOwn(group: DirectTimelineGroup): boolean {
  return !isLineGroup(group) && group.own;
}

/**
 * A DM from the peer that a newer Yappers wrote: a system line in its place, with when it was
 * written. An update shows the message itself.
 */
function PlaceholderLine({
  createdAtMs,
  timeLabel,
  label,
}: {
  createdAtMs: number;
  timeLabel: string;
  label: string;
}) {
  return (
    <div
      data-scope="messages-timeline"
      data-part="placeholder"
      className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-placeholder"
    >
      <span
        data-scope="messages-timeline"
        data-part="placeholder-text"
        data-type="caption"
        className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-placeholder-text"
      >
        {label}
      </span>
      <time
        data-scope="messages-timeline"
        data-part="placeholder-time"
        data-type="meta"
        dateTime={new Date(createdAtMs).toISOString()}
        className="hub-has-scope hub-scope-messages-timeline hub-has-part hub-part-placeholder-time"
      >
        {timeLabel}
      </time>
      <UpdateYappersButton />
    </div>
  );
}

/**
 * An empty conversation's beginning: the person, and a hello. A conversation with messages opens
 * with the quiet start divider instead (`TimelineStartDivider`).
 */
function ConversationStart({
  peer,
}: {
  peer: { accountId: string; name: string };
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  return (
    <div
      data-scope="messages-start"
      data-part="root"
      className="hub-has-scope hub-scope-messages-start hub-has-part hub-part-root"
    >
      <HubAvatar seed={peer.accountId} name={peer.name} size="md" standalone={false} />
      <p
        data-scope="messages-start"
        data-part="title"
        data-type="panel-title"
        className="hub-has-scope hub-scope-messages-start hub-has-part hub-part-title"
      >
        <span data-user-text="">{peer.name}</span>
      </p>
      <p
        data-scope="messages-start"
        data-part="detail"
        data-type="caption"
        className="hub-has-scope hub-scope-messages-start hub-has-part hub-part-detail"
      >
        {text.conversationStartEmpty}
      </p>
    </div>
  );
}

interface DirectMessageRowProps {
  accountId: string;
  message: ConversationMessageSnapshot;
  selfName: string;
  peerName: string;
  peerFriend: boolean;
  timeLabel: string;
  highlighted: boolean;
  deliveryStore: DeliveryViewStore;
  onDeliveryChanged(): void;
  /** The local id of a send the queue still holds (a pending row), else null. */
  pendingId: string | null;
}

/**
 * One direct message over `HubMessageRow`: its text as markup, links and
 * mentions with the cards under it (`useMessageBody`), the line a reply
 * quotes above it, the tick on the reader's own messages, and the actions in
 * the hover toolbar and the context menu -- Retry and Cancel while a delivery
 * can still be acted on, Copy text on any message. Memoised: a refreshed
 * projection re-renders only the rows whose tick changed. A pending row (a
 * send the queue still holds) is dimmed with the queued or sending tick and
 * no actions, or says it failed with Retry and Discard; the confirmed
 * message takes the same row.
 */
const DirectMessageRow = memo(function DirectMessageRow({
  accountId,
  message,
  selfName,
  peerName,
  peerFriend,
  timeLabel,
  highlighted,
  deliveryStore,
  onDeliveryChanged,
  pendingId,
}: DirectMessageRowProps) {
  const { locale, localeTag, messages } = useI18n();
  const navigate = useNavigate();
  const editTimeFormat = useMemo(
    () => new Intl.DateTimeFormat(localeTag, { dateStyle: "long", timeStyle: "medium" }),
    [localeTag],
  );
  const text = messages.messages;
  const composerText = messages.composer;
  const confirm = useConfirm();
  const [menu, setMenu] = useState<{
    position: ContextMenuPosition;
    anchor: HTMLElement | null;
    /** The text selected in the row when the menu opened; null for a menu opened without one. */
    selectedText: string | null;
    /** The actions of the file the pointer was on, null for a menu opened elsewhere. */
    fileItems: HubMenuEntry[] | null;
  } | null>(null);
  const deliveryId = message.deliveryId;
  // A mini app message (note 33, S4): the host's instance for this DM, if it holds one.
  const app = useWebxdcStore((state) => instanceForMessage(state, message.peerAccountId, deliveryId));
  // Save fetches the bundle first when this device does not hold it, as Open does.
  const appBundle = app === undefined ? undefined : message.attachments.find((file) => file.contentId === app.bundleContentId);
  const saveYapp = useSaveYappMenuEntry(app, appBundle === undefined ? null
    : { chat: { kind: "dm", peerAccountId: message.peerAccountId, name: peerName }, bundle: appBundle });
  const delivery = useSyncExternalStore(
    deliveryStore.subscribe,
    () => deliveryStore.get(deliveryId),
    () => deliveryStore.get(deliveryId),
  );
  const pending = useDirectPendingStatus(pendingId);
  const actions = useRef<DeliveryActions | null>(null);
  const actionable = delivery?.actionable === true;
  const own = message.direction === "outgoing";
  // Your own message that came back from a friend's copy after a restore: it is not author-verified.
  const restoredFromFriend = own && message.friendCopy === true;
  // "Bring back to chat": a reply to this Yapp's own message, so the same instance shows at the bottom.
  const bringBack = useBringBack(app === undefined || appBundle === undefined || app.needsNewer || pendingId !== null ? null : {
    kind: "dm",
    accountId,
    peerAccountId: message.peerAccountId,
    deliveryId,
    instance: app.instance,
    name: webxdcDisplayName(app),
    authorAccountId: own ? accountId : message.peerAccountId,
    authorName: own ? selfName : peerName,
  });
  const bringBackToolbar = bringBackToolbarItem(bringBack, messages.webxdc.bringBack);
  const yappItems: HubToolbarItem[] = bringBackToolbar === null ? [] : [bringBackToolbar];
  // Reply (test round 1, T20): offered on a DM that has been sent or has arrived, while the conversation's
  // composer takes replies.
  const replyKey = directSendKey(accountId, message.peerAccountId);
  const replyable = useCanReply(replyKey) && pendingId === null;
  const startReply = useCallback(() => {
    composerReplies.begin(replyKey, directReplyOf(message, accountId, peerName));
  }, [accountId, message, peerName, replyKey]);
  // The embedded link preview's picture is one of the message's files: it shows inside the card
  // (or nowhere, when the card is not shown), never again in the file list.
  const thumbnailFile = message.linkPreview?.thumbnail === undefined
    ? undefined : message.attachments[message.linkPreview.thumbnail];
  // A video's poster is one of the message's own files: it shows on the video, never as a file.
  const posters = posterPairs(message.videoPosters, message.attachments.length);
  const renderThumbnail = (index: number): ReactNode => {
    const file = message.attachments[index];
    return file === undefined || file.state !== "available" ? null : fileCard(file);
  };
  const gifCard =
    (message.gif !== undefined && message.gif !== null) || message.gifInvalid === true ? (
      <GifCard gif={message.gif} invalid={message.gifInvalid === true} messageId={message.deliveryId} />
    ) : undefined;
  // Review M4: a DM sticker is its one file. The host checks the shared
  // sticker store first, so a pack or an earlier chat's copy renders without
  // this message's attachment being fetched.
  const stickerFile = message.sticker !== undefined && message.sticker !== null
    && message.attachments.length === 1 ? message.attachments[0] : undefined;
  const isSticker = message.sticker !== undefined && message.sticker !== null;
  // A GIF's text is empty (or the protocol fallback); it never enters the text renderer, so a
  // GIPHY title or URL cannot become a preview or a link.
  const body = useMessageBody(
    gifCard !== undefined || isSticker ? null
      : message.unreadable === true ? text.unreadableMessage : message.text,
    accountId,
    false,
    message.references,
    { linkPreview: message.linkPreview ?? null, renderThumbnail },
    own ? null : message.peerAccountId,
    own,
  );
  const emojiOnly = useMemo(() => isEmojiOnlyMessage(message.text), [message.text]);
  const time = useMemo(
    () => ({ label: timeLabel, dateTime: new Date(message.createdAtMs).toISOString() }),
    [message.createdAtMs, timeLabel],
  );

  const reactable = pendingId === null;
  const [pickerOpen, setPickerOpen] = useState(false);
  /** The phone's reaction sheet, opened by the menu's Add reaction (a phone row has no toolbar). */
  const [phonePicker, setPhonePicker] = useState<MobileSheetOrigin | null>(null);
  // #37: when it was sent, and when this device received it.
  const [infoOpen, setInfoOpen] = useState(false);
  const [reactionBusy, setReactionBusy] = useState(false);
  const [pinBusy, setPinBusy] = useState(false);
  // #51: toggles wait DM_REACTION_DEBOUNCE_MS; only those that end where they did not begin are sent.
  const [pendingReactions, setPendingReactions] =
    useState<ReadonlyMap<string, PendingReaction>>(NO_PENDING);
  const pendingRef = useRef<Map<string, PendingReaction>>(new Map());
  const flushTimer = useRef<number | null>(null);
  const rowRef = useRef<HTMLElement | null>(null);
  const reactionScope = useRef(0);
  const actualReactions = message.reactions ?? NO_REACTIONS;
  const visibleReactions = useMemo(
    () => applyPendingReactions(actualReactions, pendingReactions),
    [actualReactions, pendingReactions],
  );
  const reactionNaming = useMemo<ScopedAuthorNaming>(
    () => ({
      localAccountId: accountId,
      localName: selfName,
      youLabel: messages.voice.you,
      contacts: [],
      memberNames: new Map([[message.peerAccountId, peerName]]),
    }),
    [accountId, selfName, messages.voice.you, message.peerAccountId, peerName],
  );
  const localReactorsSummary = useCallback(
    (reaction: ScopedReaction): readonly string[] => [
      ...(reaction.reactedByMe ? [accountId] : []),
      ...(reaction.count > (reaction.reactedByMe ? 1 : 0) ? [message.peerAccountId] : []),
    ],
    [accountId, message.peerAccountId],
  );
  const flushReactions = useCallback(async () => {
    flushTimer.current = null;
    const toggles = changedReactions(pendingRef.current);
    pendingRef.current = new Map();
    if (toggles.length === 0) {
      setPendingReactions(NO_PENDING);
      return;
    }
    const scope = reactionScope.current;
    setReactionBusy(true);
    // Every toggle is sent even after the row went away; the scope only gates what it shows.
    const sent = await sendReactionToggles(toggles, (emoji, present) =>
      setDirectMessageReaction(message.peerAccountId, message.deliveryId, emoji, present),
    );
    if (scope !== reactionScope.current) return;
    if (sent.failed) {
      toast.show({
        tone: "danger",
        title: text.reactionFailed,
        description: text.reactionError(commandErrorCode(sent.error)),
        dedupeKey: `dm-reaction:${message.deliveryId}`,
      });
    }
    // A reaction to a friend who is offline waits in the mailbox like a message does; that is
    // the normal path, so it raises no toast (decision 2026-11-17).
    // Actual send/pending outcome ends the optimistic count; archived projection is authoritative.
    setPendingReactions(new Map(pendingRef.current));
    setReactionBusy(false);
    await conversationQueryAdapter.refreshReactionTarget(
      accountId,
      message.peerAccountId,
      message.deliveryId,
    );
  }, [accountId, message.deliveryId, message.peerAccountId, text]);
  const flushRef = useRef(flushReactions);
  flushRef.current = flushReactions;
  useEffect(() => {
    reactionScope.current += 1;
    setReactionBusy(false);
    setPendingReactions(NO_PENDING);
    setPickerOpen(false);
    setPhonePicker(null);
    return () => {
      // Leaving the row sends what it holds at once rather than dropping it.
      if (flushTimer.current !== null) {
        window.clearTimeout(flushTimer.current);
        void flushRef.current();
      }
      reactionScope.current += 1;
    };
  }, [accountId, message.deliveryId, message.peerAccountId]);
  const toggleReaction = useCallback(
    (emoji: string, present: boolean) => {
      if (!reactable) return;
      if (present) recordRecentEmoji(emoji);
      const initial =
        pendingRef.current.get(emoji)?.initial ??
        actualReactions.find((chip) => chip.emoji === emoji)?.reactedByMe ??
        false;
      pendingRef.current.set(emoji, { initial, latest: present });
      setPendingReactions(new Map(pendingRef.current));
      if (flushTimer.current !== null) window.clearTimeout(flushTimer.current);
      flushTimer.current = window.setTimeout(
        () => void flushRef.current(),
        DM_REACTION_DEBOUNCE_MS,
      );
    },
    [actualReactions, reactable],
  );
  const reactionItems: HubToolbarItem[] = reactable
    ? [
        {
          id: "react",
          disabled: reactionBusy,
          content: (
            <ScopedReactionPicker
              place="toolbar"
              onPick={(emoji) => toggleReaction(emoji, true)}
              onOpenChange={setPickerOpen}
            />
          ),
        },
      ]
    : [];
  const openReactionPicker = useCallback(() => {
    if (isMobileRuntime()) {
      setPhonePicker(mobileMenuRowOrigin(rowRef.current, "react"));
      return;
    }
    window.requestAnimationFrame(() =>
      rowRef.current?.querySelector<HTMLButtonElement>('[data-action="react"]')?.click(),
    );
  }, []);

  const copyToClipboard = useCallback((value: string) => {
    void navigator.clipboard.writeText(value).then(
      () => announceMessage(text.copied),
      () => toast.show({ tone: "danger", title: text.copyFailed }),
    );
  }, [text]);

  const copyText = useCallback(() => {
    copyToClipboard(message.text);
  }, [copyToClipboard, message.text]);

  // Edit in place and delete for everyone (P-MULTI-DEVICE-DM, D4): the reader's own sent DMs.
  const changeable = own && pendingId === null;
  // Review M8: a GIF has no text to edit; it is deleted, not edited.
  const editable = changeable && gifCard === undefined && !isSticker;
  const [editing, setEditing] = useState(false);
  const startEdit = useCallback(() => setEditing(true), []);
  const endEdit = useCallback(() => setEditing(false), []);
  const refreshConversation = useCallback(() => {
    void conversationQueryAdapter.refreshNewest(accountId, message.peerAccountId);
  }, [accountId, message.peerAccountId]);
  // An edit shows on an older page too: the page around the DM is read again (audit FE-01).
  const refreshEdited = useCallback(() => {
    const { deliveryId, peerAccountId } = message;
    void conversationQueryAdapter.refreshAfterChange(accountId, peerAccountId, deliveryId);
  }, [accountId, message.deliveryId, message.peerAccountId]);
  const requestDelete = useCallback(
    (from?: { shiftKey: boolean }) => {
      void confirm(
        {
          title: text.deleteMessageTitle,
          description: text.deleteMessageDetail,
          confirmLabel: text.deleteMessage,
          tone: "danger",
          target: {
            key: `dm-delete:${accountId}:${message.deliveryId}`,
            isCurrent: () => {
              const state = conversationStore.getState();
              return (
                state.accountId === accountId &&
                state.entries[conversationKey(accountId, message.peerAccountId)]?.messages.some(
                  (row) => row.deliveryId === message.deliveryId,
                ) === true
              );
            },
          },
          action: async () => {
            try {
              const response = await deleteDirectMessage(message.peerAccountId, message.deliveryId);
              if (
                response.accountId !== accountId ||
                response.peerAccountId !== message.peerAccountId
              ) {
                return { ok: false, message: messages.common.confirm.invalidated };
              }
              conversationStore
                .getState()
                .applyDeletedMessage(accountId, message.peerAccountId, message.deliveryId);
              refreshConversation();
              return { ok: true };
            } catch (error) {
              return { ok: false, message: text.changeError(commandErrorCode(error)) };
            }
          },
        },
        from,
      );
    },
    [
      accountId,
      confirm,
      message.deliveryId,
      message.peerAccountId,
      messages.common.confirm.invalidated,
      refreshConversation,
      text,
    ],
  );
  const changeItems: HubToolbarItem[] = changeable
    ? [
        ...(editable
          ? [{
              id: "edit",
              content: (
                <HubIconButton
                  label={text.editMessage}
                  size="sm"
                  icon={<Pencil aria-hidden="true" />}
                  onClick={startEdit}
                />
              ),
            }]
          : []),
        {
          id: "delete",
          content: (
            <HubIconButton
              label={text.deleteMessage}
              size="sm"
              icon={<Trash2 aria-hidden="true" />}
              onClick={(event) => requestDelete({ shiftKey: event.shiftKey })}
            />
          ),
        },
      ]
    : [];

  async function togglePin() {
    if (pinBusy) return;
    setPinBusy(true);
    try {
      await pinDirectMessage(message.peerAccountId, message.deliveryId, !message.pinned);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: message.pinned ? text.unpinFailed : text.pinFailed,
        description: messages.scopedSpaces.errorMessage(commandErrorCode(error)),
        dedupeKey: `dm-pin:${message.deliveryId}`,
      });
    } finally {
      setPinBusy(false);
    }
  }

  // Forward (Telegram-like): text, files and stickers; polls, mini apps and GIFs stay.
  const forwarded = pendingId === null && message.unreadable !== true ? forwardPayload({
    readable: true,
    special: message.poll != null || gifCard !== undefined || (app !== undefined && app !== null)
      || message.attachments.some((file) => file.fileName.toLowerCase().endsWith(".xdc")),
    text: message.text,
    // A video's poster and a link preview's picture are made by the app, not the message's own files.
    files: message.attachments.filter((_, index) => !posters.isPoster(index) && index !== message.linkPreview?.thumbnail).map((file): ForwardFile => ({ kind: "dm", peerAccountId: message.peerAccountId,
      deliveryId: message.deliveryId, contentId: file.contentId, fileName: file.fileName, mediaType: file.mediaType,
      plaintextBytes: file.plaintextBytes, available: file.state === "available" })),
    sticker: isSticker && message.sticker != null && message.attachments.length === 1
      ? { kind: "dm", peerAccountId: message.peerAccountId, deliveryId: message.deliveryId, title: message.sticker.title } : null,
  }) : null;

  /** Built when the menu opens, from the actions the toolbar holds right then. */
  function menuItems(): HubMenuEntry[] {
    const items: HubMenuEntry[] = [];
    if (pendingId === null) {
      items.push({
        id: "pin",
        label: pinMenuLabel(message.pinned === true, text),
        icon: message.pinned ? <PinOff aria-hidden="true" /> : <Pin aria-hidden="true" />,
        disabled: pinBusy,
        onSelect: () => void togglePin(),
      });
    }
    if (reactable) {
      items.push({
        id: "react",
        label: messages.scopedSpaces.addReaction,
        icon: <SmilePlus aria-hidden="true" />,
        disabled: reactionBusy,
        onSelect: openReactionPicker,
      });
    }
    if (replyable) {
      items.push({
        id: "reply",
        label: composerText.reply,
        icon: <Reply aria-hidden="true" />,
        onSelect: startReply,
      });
    }
    if (message.poll?.canEnd === true) {
      items.push({
        id: "end-poll",
        label: messages.scopedSpaces.pollEnd,
        icon: <Square aria-hidden="true" />,
        onSelect: () => void requestEndPoll(),
      });
    }
    if (message.text.trim().length > 0 && gifCard === undefined && !isSticker) {
      items.push({
        id: "copy",
        label: text.copyText,
        icon: <Copy aria-hidden="true" />,
        onSelect: copyText,
      });
    }
    if (forwarded !== null) {
      items.push({
        id: "forward",
        label: messages.forward.forward,
        icon: <Forward aria-hidden="true" />,
        onSelect: () => void startForward({ accountId, origin: { kind: "dm", peerAccountId: message.peerAccountId }, payload: forwarded },
          confirm, messages.forward),
      });
    }
    const bringBackEntry = bringBackMenuEntry(bringBack, messages.webxdc.bringBack);
    if (bringBackEntry !== null) items.push(bringBackEntry);
    if (saveYapp !== null) items.push(saveYapp);
    items.push({
      id: "info",
      label: text.messageInfo,
      icon: <Info aria-hidden="true" />,
      onSelect: () => setInfoOpen(true),
    });
    if (!isMobileRuntime() && pendingId === null)
      items.push({
        id: "open-workspace",
        label: messages.workspaces.openInCanvas,
        icon: <LayoutGrid aria-hidden="true" />,
        onSelect: () => {
          const opened = openWorkspaceSource({
            accountId,
            source: { kind: "dm", peerId: message.peerAccountId },
            title: peerName,
            locale,
            navigate,
          });
          if (opened.status === "opened")
            void showDmMessage(accountId, message.peerAccountId, message.deliveryId);
        },
      });
    if (editable) {
      items.push({
        id: "edit",
        label: text.editMessage,
        icon: <Pencil aria-hidden="true" />,
        onSelect: startEdit,
      });
    }
    // Never-brick R4: a message given up as not delivered can be sent again as a new message.
    // Files have no held selection to resend from, so the item says to pick them again.
    if (own && delivery?.resendable === true && pendingId === null) {
      if (message.attachments.length > 0) {
        items.push({
          id: "resend",
          label: text.resendNeedsFiles,
          icon: <RotateCcw aria-hidden="true" />,
          disabled: true,
          onSelect: () => undefined,
        });
      } else if (message.text.trim().length > 0) {
        items.push({
          id: "resend",
          label: text.retrySend,
          icon: <RotateCcw aria-hidden="true" />,
          onSelect: () => {
            directSendQueue.enqueue({ accountId, peerAccountId: message.peerAccountId }, message.text);
          },
        });
      }
    }
    const current = actions.current;
    if (actionable && current !== null) {
      items.push({
        id: "retry",
        label: text.retryDelivery,
        icon: <RotateCcw aria-hidden="true" />,
        disabled: current.busy,
        onSelect: current.retry,
      });
      items.push({ kind: "separator", id: "danger" });
      items.push({
        id: "cancel",
        label: text.cancelDelivery,
        tone: "danger",
        icon: <Ban aria-hidden="true" />,
        disabled: current.busy,
        onSelect: current.cancel,
      });
    }
    if (changeable) {
      if (!(actionable && current !== null)) items.push({ kind: "separator", id: "danger" });
      items.push({
        id: "delete",
        label: text.deleteMessage,
        tone: "danger",
        icon: <Trash2 aria-hidden="true" />,
        onSelect: () => requestDelete(),
      });
    }
    return items;
  }
  const hasMenu =
    message.text.trim().length > 0 || actionable || replyable || changeable || reactable || forwarded !== null
    || bringBack !== null;

  const votePoll = useCallback(
    async (choices: number): Promise<boolean> => {
      try {
        await setDirectPollVote(message.peerAccountId, message.deliveryId, choices);
        return true;
      } catch (error) {
        toast.show({
          tone: "danger",
          title: messages.scopedSpaces.pollFailed,
          description: messages.scopedSpaces.errorMessage(commandErrorCode(error)),
        });
        return false;
      }
    },
    [message.deliveryId, message.peerAccountId, messages, toast],
  );

  const requestEndPoll = useCallback(async () => {
    const answer = await confirm({
      title: messages.scopedSpaces.pollEndTitle,
      description: messages.scopedSpaces.pollEndDetail,
      confirmLabel: messages.scopedSpaces.pollEnd,
      tone: "danger",
      target: {
        key: `dm-poll:${message.deliveryId}`,
        isCurrent: () => message.poll?.canEnd === true,
      },
    });
    if (answer.status !== "confirmed") return;
    try {
      await endDirectPoll(message.peerAccountId, message.deliveryId);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: messages.scopedSpaces.pollFailed,
        description: messages.scopedSpaces.errorMessage(commandErrorCode(error)),
      });
    }
  }, [confirm, message.deliveryId, message.peerAccountId, message.poll?.canEnd, messages, toast]);

  // The files a message carries (test round 1, T29h) under its text and the cards that come with it.
  // A mini app's bundle shows as its card, never as a file.
  const files = message.attachments.filter(
    // The preview's picture leaves the list only where the card draws it; a file that cannot be
    // drawn there (not downloaded yet) stays an ordinary file the reader can see and open.
    (file, index) => file !== appBundle && !posters.isPoster(index)
      && (file !== thumbnailFile || file.state !== "available"),
  );
  const appCard = app === undefined || appBundle === undefined ? null : (
    <WebxdcCard
      instance={app}
      chat={{ kind: "dm", peerAccountId: message.peerAccountId, name: peerName }}
      selfName={selfName}
      senderName={own ? selfName : peerName}
      bundle={appBundle}
    />
  );
  const shown = message.poll == null
    ? body
    : withPollCard(
        body,
        <PollCard
          poll={message.poll}
          naming={reactionNaming}
          voters={directPollVoters(message.peerAccountId, message.deliveryId)}
          onVote={votePoll}
        />,
      );
  const fileCard = (file: DmAttachmentSnapshot) => (
    <DmAttachmentView
      key={file.contentId}
      accountId={accountId}
      peerAccountId={message.peerAccountId}
      deliveryId={message.deliveryId}
      attachment={file}
      received={message.direction === "incoming"}
      friend={peerFriend}
      peerName={peerName}
      senderName={message.direction === "outgoing" ? selfName : peerName}
      posterAttachment={message.attachments[posters.posterOf(message.attachments.indexOf(file)) ?? -1]}
    />
  );
  const stickerView = stickerFile !== undefined && message.sticker !== undefined
    && message.sticker !== null ? (
      <DmStickerView
        peerAccountId={message.peerAccountId}
        deliveryId={message.deliveryId}
        held={stickerFile.state === "available"}
        sticker={message.sticker}
        fallback={fileCard(stickerFile)}
        sender={message.direction === "outgoing" ? accountId : message.peerAccountId}
        nameOf={(account) => account === message.peerAccountId ? peerName : account === accountId ? selfName : undefined}
      />
    ) : undefined;
  const expression = gifCard !== undefined || isSticker;
  const content: MessageRowContent = {
    kind: "available",
    text: editing ? null : expression ? null : shown.text,
    body: expression ? undefined : shown.body,
    embeds: gifCard ?? stickerView ?? (editing ? (
      <DmMessageEditor
        peerAccountId={message.peerAccountId}
        deliveryId={message.deliveryId}
        initial={message.text}
        onSaved={refreshEdited}
        onDone={endEdit}
      />
    ) : (
      shown.embeds
    )),
    attachments:
      stickerView !== undefined || (files.length === 0 && appCard === null) ? undefined : (
        <>
          {appCard}
          {renderAttachments(files, fileCard)}
        </>
      ),
  };
  // The line a reply quotes of the message it answers, above the text.
  const reply =
    message.replyTo === null ? undefined : (
      <DmReplyQuote
        reply={message.replyTo}
        names={{ accountId, selfName, peerName }}
        peerAccountId={message.peerAccountId}
      />
    );

  if (pending !== undefined && pendingId !== null) {
    const tick = pendingDirectTick(pending.state);
    const failedCode = pending.errorCode ?? "message_send_failed";
    // The same element as a confirmed row's first child, so confirming keeps the DOM row.
    return (
      <>
        <HubMessageRow
          messageKey={directMessageKey(message)}
          content={{
            kind: "available",
            text: body.text,
            body: body.body,
            embeds: body.embeds,
            attachments:
              files.length === 0 ? undefined : (
                <DmPendingFiles files={files} failed={pending.state === "failed"} />
              ),
          }}
          reply={reply}
          own
          time={time}
          data-pending={pending.state}
          actionsOpen={menu !== null}
          onContextMenu={(event) => {
            const selectedText = selectedMessageText(
              event.currentTarget,
              event.target,
              window.getSelection(),
            );
            if (selectedText === null && pending.state !== "failed") return;
            event.preventDefault();
            if (selectedText === null) event.currentTarget.focus({ preventScroll: true });
            setMenu({
              position: { x: event.clientX, y: event.clientY },
              anchor: null,
              selectedText,
              fileItems: null,
            });
          }}
          tick={<DeliveryIndicator tick={tick} />}
          reactions={
            pending.state === "failed" ? (
              <p
                data-scope="space-message"
                data-part="failed"
                data-type="caption"
                role="status"
                className="hub-has-scope hub-scope-space-message hub-has-part hub-part-failed"
              >
                <span
                  data-scope="space-message"
                  data-part="failed-text"
                  className={
                    "hub-has-scope " +
                    "hub-scope-space-message " +
                    "hub-has-part " +
                    "hub-part-failed-text"
                  }
                >
                  {pending.discard === "pending" ? composerText.discardSendPending
                    : pending.discard === "failed" ? composerText.discardSendFailed
                    : files.length > 0 ? messages.dmFiles.sendFailed(failedCode) : text.sendFailed(failedCode)}
                </span>
                {pending.discard === undefined && (files.length === 0 || dmSendRetryable(failedCode)) && (
                  <HubButton
                    variant="link"
                    size="xs"
                    onClick={() => directSendQueue.retry(pendingId)}
                  >
                    {text.retrySend}
                  </HubButton>
                )}
                <HubButton
                  variant="link"
                  size="xs"
                  disabled={pending.discard === "pending"}
                  onClick={() =>
                    void askDiscardSend(confirm, directSendQueue, pendingId, composerText)
                  }
                >
                  {pending.discard === "failed" ? composerText.discardSendRetry : text.discardMessage}
                </HubButton>
              </p>
            ) : undefined
          }
        />
        {menu !== null && pending.discard !== "pending" && (
          <HubContextMenuLayer
            label={text.messageActions}
            position={menu.position}
            anchor={menu.anchor}
            onClose={() => setMenu(null)}
            items={withSelectedTextCopy(
              pending.state === "failed"
                ? [
                    ...(pending.discard === undefined && (files.length === 0 || dmSendRetryable(failedCode))
                      ? [
                          {
                            id: "retry-send",
                            label: text.retrySend,
                            icon: <RotateCcw aria-hidden="true" />,
                            onSelect: () => directSendQueue.retry(pendingId),
                          },
                        ]
                      : []),
                    {
                      id: "discard-send",
                      label: pending.discard === "failed" ? composerText.discardSendRetry : text.discardMessage,
                      tone: "danger",
                      icon: <Trash2 aria-hidden="true" />,
                      onSelect: () =>
                        askDiscardSend(confirm, directSendQueue, pendingId, composerText).then(
                          () => undefined,
                        ),
                    },
                  ]
                : [],
              menu.selectedText,
              messages.common.textEditing.copy,
              copyToClipboard,
              <Copy aria-hidden="true" />,
            )}
          />
        )}
      </>
    );
  }

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    // A window opened from the row (the file viewer) is a portal: its menu is its own.
    if (!(event.target instanceof Node) || !event.currentTarget.contains(event.target)) return;
    const selectedText = selectedMessageText(
      event.currentTarget,
      event.target,
      window.getSelection(),
    );
    const fileItems = attachmentMenuAt(event.target);
    if (!hasMenu && selectedText === null && fileItems === null) return;
    event.preventDefault();
    rowRef.current = event.currentTarget;
    if (selectedText === null) event.currentTarget.focus({ preventScroll: true });
    setMenu({
      position: { x: event.clientX, y: event.clientY },
      anchor: null,
      selectedText,
      fileItems,
    });
  }

  function openMenuFromKeyboard(event: KeyboardEvent<HTMLElement>) {
    // R on the focused row answers it.
    if (replyable && event.target === event.currentTarget && isReplyKey(event)) {
      event.preventDefault();
      startReply();
      return;
    }
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    // On a file of the row (its focused open button), the menu opens with the file's actions.
    const onFile = event.target !== event.currentTarget && event.target instanceof HTMLElement
      && event.currentTarget.contains(event.target);
    const fileItems = onFile ? attachmentMenuAt(event.target) : null;
    if (event.target !== event.currentTarget && fileItems === null) return;
    if (!hasMenu && fileItems === null) return;
    event.preventDefault();
    rowRef.current = event.currentTarget;
    const anchor = fileItems !== null && event.target instanceof HTMLElement ? event.target : event.currentTarget;
    const rect = anchor.getBoundingClientRect();
    setMenu({
      position: { x: rect.left, y: rect.bottom },
      anchor,
      selectedText: null,
      fileItems,
    });
  }

  return (
    <>
      <HubMessageRow
        messageKey={directMessageKey(message)}
        content={content}
        edited={
          (message.editedAtMs != null && !editing) || restoredFromFriend ? (
            <>
              {message.editedAtMs != null && !editing && (
                <HubTooltip kind="description" content={editTimeFormat.format(message.editedAtMs)}>
                  <time dateTime={new Date(message.editedAtMs).toISOString()} tabIndex={0}>
                    {text.editedMarker}
                  </time>
                </HubTooltip>
              )}
              {message.editedAtMs != null && !editing && restoredFromFriend ? " " : null}
              {restoredFromFriend && <FriendCopyMarker friendName={peerName} />}
            </>
          ) : undefined
        }
        editing={editing}
        actionsOpen={menu !== null || pickerOpen || phonePicker !== null}
        marker={message.pinned || message.forwarded === true || message.aiSentBy ? (
          <>
            {message.pinned && <PinnedMarker label={text.pinnedMarker} />}
            {message.forwarded === true && <ForwardedMarker label={messages.forward.forwarded} />}
            {message.aiSentBy && (
              <AiSentMarker botName={message.aiSentBy.botName} person={own ? null : peerName} />
            )}
          </>
        ) : undefined}
        reply={reply}
        own={own}
        time={time}
        highlighted={highlighted}
        mentioned={!own && (body.mentionsReader || message.replyTo?.mentionsReader === true)}
        tick={
          delivery === undefined ? undefined : (
            <DeliveryIndicator tick={{ state: delivery.tick, label: delivery.label }} />
          )
        }
        aria-busy={reactionBusy || undefined}
        reactions={
          <ScopedReactionBar
            reactions={visibleReactions}
            naming={reactionNaming}
            localReactorsSummary={localReactorsSummary}
            onToggle={
              reactable && !reactionBusy ? (emoji, present) => toggleReaction(emoji, present) : null
            }
            onPickerOpenChange={setPickerOpen}
          />
        }
        toolbar={
          editing ? undefined : own && actionable ? (
            <DeliveryToolbar
              message={message}
              peerName={peerName}
              deliveryStore={deliveryStore}
              actionsRef={actions}
              onDeliveryChanged={onDeliveryChanged}
              onReply={replyable ? startReply : null}
              changeItems={[...reactionItems, ...yappItems, ...changeItems]}
            />
          ) : replyable || changeItems.length > 0 || reactionItems.length > 0 || yappItems.length > 0 ? (
            <HubToolbar
              items={[
                ...reactionItems,
                ...(replyable ? [replyToolbarItem(composerText.reply, startReply)] : []),
                ...yappItems,
                ...changeItems,
              ]}
              label={text.messageActions}
            />
          ) : undefined
        }
        aria-haspopup={hasMenu ? "menu" : undefined}
        data-emoji-only={emojiOnly ? "" : undefined}
        data-archive-seq={message.archiveSeq}
        onContextMenu={openMenuFromPointer}
        onKeyDown={openMenuFromKeyboard}
      />
      {menu !== null && (
        <HubContextMenuLayer
          label={text.messageActions}
          items={withSelectedTextCopy(
            withAttachmentMenu(menuItems(), menu.fileItems, messages.forward.fileActions),
            menu.selectedText,
            messages.common.textEditing.copy,
            copyToClipboard,
            <Copy aria-hidden="true" />,
          )}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
      {infoOpen && (
        <MessageInfoDialog
          open
          onClose={() => setInfoOpen(false)}
          sentAtMs={message.createdAtMs}
          receivedAtMs={own ? null : message.admittedAtMs}
          friendName={peerName}
          friendCopy={message.friendCopy === true}
        />
      )}
      {phonePicker !== null && reactable && (
        <MobileEmojiSheet
          opener={phonePicker.opener}
          from={phonePicker.from}
          label={messages.scopedSpaces.reactionPickerLabel}
          onClose={() => setPhonePicker(null)}
          onPick={(emoji) => toggleReaction(emoji, true)}
        />
      )}
    </>
  );
});

/** The toolbar's Reply button (test round 1, T20). */
function replyToolbarItem(label: string, onReply: () => void): HubToolbarItem {
  return {
    id: "reply",
    content: (
      <HubIconButton
        label={label}
        size="sm"
        icon={<Reply aria-hidden="true" />}
        shortcut={{ keys: ["R"] }}
        onClick={onReply}
      />
    ),
  };
}

/**
 * Retry and Cancel of an own message whose delivery can still be acted on (only such rows mount it),
 * after Reply where the conversation's composer takes replies.
 */
function DeliveryToolbar({
  message,
  peerName,
  deliveryStore,
  actionsRef,
  onDeliveryChanged,
  onReply,
  changeItems,
}: {
  message: ConversationMessageSnapshot;
  peerName: string;
  deliveryStore: DeliveryViewStore;
  actionsRef: MutableRefObject<DeliveryActions | null>;
  onDeliveryChanged(): void;
  onReply: (() => void) | null;
  /** Edit and Delete of the reader's own DM. */
  changeItems: readonly HubToolbarItem[];
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const deliveryId = message.deliveryId;
  const isActionable = useCallback(
    () => deliveryStore.get(deliveryId)?.actionable === true,
    [deliveryId, deliveryStore],
  );
  const actions = useDeliveryActions(message, peerName, isActionable, onDeliveryChanged);
  actionsRef.current = actions;
  useEffect(
    () => () => {
      actionsRef.current = null;
    },
    [actionsRef],
  );
  const items: HubToolbarItem[] = [
    ...(onReply === null ? [] : [replyToolbarItem(messages.composer.reply, onReply)]),
    {
      id: "retry",
      disabled: actions.busy,
      content: (
        <HubIconButton
          label={text.retryDelivery}
          size="sm"
          icon={<RotateCcw aria-hidden="true" />}
          aria-busy={actions.busy || undefined}
          onClick={actions.retry}
        />
      ),
    },
    {
      id: "cancel",
      disabled: actions.busy,
      content: (
        <HubIconButton
          label={text.cancelDelivery}
          size="sm"
          tone="danger"
          icon={<Ban aria-hidden="true" />}
          onClick={actions.cancel}
        />
      ),
    },
    ...changeItems,
  ];
  return <HubToolbar items={items} label={text.messageActions} />;
}
