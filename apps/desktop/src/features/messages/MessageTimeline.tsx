import { Ban, Copy, Link2, RotateCcw } from "lucide-react";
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
} from "react";
import { useNavigate } from "react-router";

import { openScopedSpaceJoin } from "../../app/open-intents/scopedJoinLinkPrefill";
import type {
  ActivityItemSnapshot,
  ConversationMessageSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import type { DmCallLogEntry } from "../../bridge/dmCallsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { packPalette } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { userTextLang } from "../../shared/theme/userTextLang";
import { fnv1a32 } from "../../shared/ui/art/seed";
import {
  HubTimeline,
  type OlderStatus,
  type TimelineGroupInfo,
} from "../../shared/ui/composite/HubTimeline";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import {
  HubMessageRow,
  type MessageRowContent,
} from "../../shared/ui/composite/HubMessageRow";
import { localDayKey } from "../../shared/ui/composite/messageGrouping";
import { toast } from "../../shared/ui/overlay/toast";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
} from "../../shared/ui/primitive/HubMenu";
import {
  HubToolbar,
  type HubToolbarItem,
} from "../../shared/ui/primitive/HubToolbar";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import {
  scopedDayDetail,
  scopedDayDetailFormat,
} from "../scopedSpaces/scopedTimelineAdapter";
import {
  isCallLineGroup,
  mergeCallLines,
  type DirectTimelineGroup,
} from "./calls/callTimeline";
import { DmCallLine } from "./calls/DmCallLine";
import {
  DeliveryIndicator,
  useDeliveryActions,
  type DeliveryActions,
} from "./DeliveryIndicator";
import { dmSendRetryable } from "./dmAttachmentModel";
import { DmAttachmentView } from "./DmAttachmentView";
import { DmPendingFiles } from "./DmPendingFiles";
import {
  detectSpaceInviteLinkMessage,
  isEmojiOnlyMessage,
  type SpaceInviteLinkMessage,
} from "./messagePresentation";
import { sendTick } from "../../state/sendQueue";
import { directSendQueue, useDirectPendingStatus } from "./directSendQueue";
import { highestIncomingArchiveSequence } from "./messagesModel";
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

const NO_CALLS: readonly DmCallLogEntry[] = [];

export interface MessageTimelineProps {
  /** The conversation (`conversationKey`): a new one resets the "New messages" divider. */
  scopeKey: string;
  /** The reader's account. */
  accountId: string;
  /** The reader's own name, as their messages are signed. */
  selfName: string;
  peer: { accountId: string; name: string };
  /** Newest first, as the conversation store holds them. */
  messages: readonly ConversationMessageSnapshot[];
  /** The reader's sends the conversation does not hold yet, oldest first (`pendingDirectMessage`). */
  pending: readonly ConversationMessageSnapshot[];
  /** Confirmed delivery ids to the local ids their pending rows had: the rows keep their keys. */
  rowKeys: ReadonlyMap<string, string>;
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  olderStatus: OlderStatus;
  olderErrorCode: string | null;
  onLoadOlder(): void;
  /** The reader reached the newest message while the window was visible: mark through this incoming message. */
  onVisibleIncoming(archiveSeq: string): void;
  sendResponses: Record<string, PacketDeliveryResponse>;
  activityItems: readonly ActivityItemSnapshot[];
  /** A delivery action ran: the projection refreshes. */
  onDeliveryChanged(): void;
  /** This device's finished calls with the peer, oldest first: each is a line in the timeline. */
  calls?: readonly DmCallLogEntry[];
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
          before !== undefined && before.tick === view.tick && before.actionable === view.actionable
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
  olderStatus,
  olderErrorCode,
  onLoadOlder,
  onVisibleIncoming,
  sendResponses,
  activityItems,
  onDeliveryChanged,
  calls = NO_CALLS,
  highlightKey = null,
  onHighlightEnd,
}: MessageTimelineProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const { effective } = useAppearance();
  // Sky keeps the tick in its own column; the other concepts write it after the text (as in Spaces).
  const metaPlacement = effective.experience === "sky" ? "end" : "inline";
  const people = packPalette(effective.look).people;
  const personColor = useCallback(
    (accountKey: string) => people[fnv1a32(accountKey) % people.length]?.ink,
    [people],
  );

  // The divider marks what was unread when this conversation opened and
  // stays for the visit, as in a Space channel.
  const [divider, setDivider] = useState(() => ({
    scopeKey,
    key: firstUnreadKey(history, readThroughSeq),
  }));
  if (divider.scopeKey !== scopeKey) {
    setDivider({ scopeKey, key: firstUnreadKey(history, readThroughSeq) });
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
  // The calls' lines among them, once the history reaches back to where they happened.
  const timelineGroups = useMemo(
    () => mergeCallLines(groups, calls, nextBeforeSeq !== null),
    [groups, calls, nextBeforeSeq],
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
        >
          <HubMessageGroup
            author={{ name, seed }}
            time={{
              label: timeFormat.format(group.startedAtMs),
              dateTime: new Date(group.startedAtMs).toISOString(),
            }}
            own={group.own}
          >
            {group.messages.map((message) => (
              <DirectMessageRow
                key={rows.current.rowKeys.get(message.deliveryId) ?? message.deliveryId}
                pendingId={rows.current.pendingIds.has(message.deliveryId) ? message.deliveryId : null}
                accountId={accountId}
                message={message}
                peerName={peer.name}
                timeLabel={timeFormat.format(message.createdAtMs)}
                highlighted={info.highlightedKey === directMessageKey(message)}
                metaPlacement={metaPlacement}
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
      metaPlacement,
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
      ) : (
        renderMessageGroup(group, info)
      ),
    [renderMessageGroup, timeFormat],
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

  // Reading marks only while the window is visible; reaching the newest
  // while hidden marks as soon as the window shows again.
  const latest = useRef({ history, onVisibleIncoming });
  latest.current = { history, onVisibleIncoming };
  const reachedWhileHidden = useRef(false);
  const markNewest = useCallback(() => {
    const archiveSeq = highestIncomingArchiveSequence(latest.current.history);
    if (archiveSeq !== null) latest.current.onVisibleIncoming(archiveSeq);
  }, []);
  const reachNewest = useCallback(() => {
    if (document.visibilityState !== "visible") {
      reachedWhileHidden.current = true;
      return;
    }
    reachedWhileHidden.current = false;
    markNewest();
  }, [markNewest]);
  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState !== "visible" || !reachedWhileHidden.current) return;
      reachedWhileHidden.current = false;
      markNewest();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, [markNewest]);

  const announce = useCallback(
    (count: number) => text.newMessagesFrom(peer.name, count),
    [peer.name, text],
  );

  return (
    <HubTimeline
      groups={timelineGroups}
      groupKey={groupKey}
      renderGroup={renderGroup}
      head={<ConversationStart peer={peer} empty={newestFirst.length === 0} />}
      hasOlder={nextBeforeSeq !== null}
      olderStatus={olderStatus}
      onLoadOlder={onLoadOlder}
      onReachNewest={reachNewest}
      jumpLabel={text.jumpToNew}
      newDividerKey={groupKeyOf(groups, unreadKey)}
      newDivider={{ label: text.newMessagesDivider, read: false }}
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
    />
  );
}

function groupKey(group: DirectTimelineGroup): string {
  return group.key;
}

// A call's line is no message: it never counts as one that arrived, or as the reader's own.
function messageCount(group: DirectTimelineGroup): number {
  return isCallLineGroup(group) ? 0 : group.messages.length;
}

function messageKeys(group: DirectTimelineGroup): readonly string[] {
  return isCallLineGroup(group) ? [] : group.messages.map(directMessageKey);
}

function isOwn(group: DirectTimelineGroup): boolean {
  return !isCallLineGroup(group) && group.own;
}

/**
 * The beginning of the conversation, once the oldest page is loaded: the
 * person, and what this history is -- the copy this device holds.
 */
function ConversationStart({
  peer,
  empty,
}: {
  peer: { accountId: string; name: string };
  empty: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  return (
    <div data-scope="messages-start" data-part="root">
      <HubAvatar seed={peer.accountId} name={peer.name} size="2xl" standalone={false} />
      <p data-scope="messages-start" data-part="title" data-type="channel-title">
        <span lang={userTextLang(peer.name)}>{peer.name}</span>
      </p>
      <p data-scope="messages-start" data-part="detail" data-type="caption">
        {empty ? text.conversationStartEmpty : text.conversationStart}
      </p>
    </div>
  );
}

interface DirectMessageRowProps {
  accountId: string;
  message: ConversationMessageSnapshot;
  peerName: string;
  timeLabel: string;
  highlighted: boolean;
  metaPlacement: "end" | "inline";
  deliveryStore: DeliveryViewStore;
  onDeliveryChanged(): void;
  /** The local id of a send the queue still holds (a pending row), else null. */
  pendingId: string | null;
}

/**
 * One direct message over `HubMessageRow`: plain text (or the invitation
 * card), the tick on the reader's own messages, and the actions in the
 * hover toolbar and the context menu -- Retry and Cancel while a delivery
 * can still be acted on, Copy text on any message. Memoised: a refreshed
 * projection re-renders only the rows whose tick changed. A pending row (a
 * send the queue still holds) is dimmed with the queued or sending tick and
 * no actions, or says it failed with Retry and Discard; the confirmed
 * message takes the same row.
 */
const DirectMessageRow = memo(function DirectMessageRow({
  accountId,
  message,
  peerName,
  timeLabel,
  highlighted,
  metaPlacement,
  deliveryStore,
  onDeliveryChanged,
  pendingId,
}: DirectMessageRowProps) {
  const { messages } = useI18n();
  const text = messages.messages;
  const [menu, setMenu] = useState<{
    position: ContextMenuPosition;
    anchor: HTMLElement | null;
  } | null>(null);
  const deliveryId = message.deliveryId;
  const delivery = useSyncExternalStore(
    deliveryStore.subscribe,
    () => deliveryStore.get(deliveryId),
    () => deliveryStore.get(deliveryId),
  );
  const pending = useDirectPendingStatus(pendingId);
  const actions = useRef<DeliveryActions | null>(null);
  const actionable = delivery?.actionable === true;
  const own = message.direction === "outgoing";
  const invite = useMemo(() => detectSpaceInviteLinkMessage(message.text), [message.text]);
  const emojiOnly = useMemo(() => isEmojiOnlyMessage(message.text), [message.text]);
  const time = useMemo(
    () => ({ label: timeLabel, dateTime: new Date(message.createdAtMs).toISOString() }),
    [message.createdAtMs, timeLabel],
  );

  const copyText = useCallback(() => {
    void navigator.clipboard.writeText(message.text).then(
      () => announceMessage(text.copied),
      () => toast.show({ tone: "danger", title: text.copyFailed }),
    );
  }, [message.text, text]);

  /** Built when the menu opens, from the actions the toolbar holds right then. */
  function menuItems(): HubMenuEntry[] {
    const items: HubMenuEntry[] = [];
    if (message.text.trim().length > 0) {
      items.push({ id: "copy", label: text.copyText, icon: <Copy aria-hidden="true" />, onSelect: copyText });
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
    return items;
  }
  const hasMenu = message.text.trim().length > 0 || actionable;

  // The invitation card, and the files a message carries (test round 1, T29h), under its text.
  const files = message.attachments;
  const content: MessageRowContent = {
    kind: "available",
    text: invite === null ? message.text : null,
    attachments:
      invite === null && files.length === 0 ? undefined : (
        <>
          {invite !== null && <SpaceInviteMessageCard accountId={accountId} invite={invite} />}
          {files.map((file) => (
            <DmAttachmentView
              key={file.contentId}
              accountId={accountId}
              peerAccountId={message.peerAccountId}
              deliveryId={message.deliveryId}
              attachment={file}
            />
          ))}
        </>
      ),
  };

  if (pending !== undefined && pendingId !== null) {
    const tick = sendTick(pending.state);
    const failedCode = pending.errorCode ?? "message_send_failed";
    // The same element as a confirmed row's first child, so confirming keeps the DOM row.
    return (
      <>
        <HubMessageRow
          messageKey={directMessageKey(message)}
          content={{
            kind: "available",
            text: message.text,
            attachments:
              files.length === 0 ? undefined : <DmPendingFiles files={files} failed={pending.state === "failed"} />,
          }}
          own
          time={time}
          metaPlacement={metaPlacement}
          data-pending={pending.state}
          tick={<DeliveryIndicator state={tick} />}
          reactions={
            pending.state === "failed" ? (
              <p data-scope="space-message" data-part="failed" data-type="caption" role="status">
                <span data-scope="space-message" data-part="failed-text">
                  {files.length > 0 ? messages.dmFiles.sendFailed(failedCode) : text.sendFailed(failedCode)}
                </span>
                {(files.length === 0 || dmSendRetryable(failedCode)) && (
                  <HubButton variant="link" size="xs" onClick={() => directSendQueue.retry(pendingId)}>
                    {text.retrySend}
                  </HubButton>
                )}
                <HubButton variant="link" size="xs" onClick={() => directSendQueue.discard(pendingId)}>
                  {text.discardMessage}
                </HubButton>
              </p>
            ) : undefined
          }
        />
      </>
    );
  }

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    if (!hasMenu || hasTextSelection()) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
  }

  function openMenuFromKeyboard(event: KeyboardEvent<HTMLElement>) {
    if (!hasMenu) return;
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    if (event.target !== event.currentTarget) return;
    event.preventDefault();
    const rect = event.currentTarget.getBoundingClientRect();
    setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
  }

  return (
    <>
      <HubMessageRow
        messageKey={directMessageKey(message)}
        content={content}
        own={own}
        time={time}
        highlighted={highlighted}
        metaPlacement={metaPlacement}
        tick={delivery === undefined ? undefined : <DeliveryIndicator state={delivery.tick} />}
        toolbar={
          own && actionable ? (
            <DeliveryToolbar
              message={message}
              peerName={peerName}
              deliveryStore={deliveryStore}
              actionsRef={actions}
              onDeliveryChanged={onDeliveryChanged}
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
          items={menuItems()}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
});

/** Retry and Cancel of an own message whose delivery can still be acted on (only such rows mount it). */
function DeliveryToolbar({
  message,
  peerName,
  deliveryStore,
  actionsRef,
  onDeliveryChanged,
}: {
  message: ConversationMessageSnapshot;
  peerName: string;
  deliveryStore: DeliveryViewStore;
  actionsRef: MutableRefObject<DeliveryActions | null>;
  onDeliveryChanged(): void;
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
  ];
  return <HubToolbar items={items} label={text.messageActions} />;
}

function hasTextSelection(): boolean {
  const selection = window.getSelection();
  return (
    selection !== null &&
    !selection.isCollapsed &&
    selection.toString().trim().length > 0
  );
}

/**
 * The DM timeline's compact "Space invitation" card (MVP plan section 2.4,
 * item 4): replaces the raw link text for a message that is exactly one
 * recognized Space link (see `detectSpaceInviteLinkMessage`'s own doc).
 * Join only ever prefills and navigates to the join screen through the same
 * `openScopedSpaceJoin` path the deep link uses -- it never redeems the
 * link itself.
 */
function SpaceInviteMessageCard({
  accountId,
  invite,
}: {
  accountId: string;
  invite: SpaceInviteLinkMessage;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  return (
    <div data-scope="messages-invite" data-part="root">
      <span data-scope="messages-invite" data-part="icon" aria-hidden="true">
        <Link2 focusable={false} />
      </span>
      <span data-scope="messages-invite" data-part="copy">
        <span data-scope="messages-invite" data-part="title" data-type="author">
          {messages.messages.spaceInviteCardTitle}
        </span>
        <span data-scope="messages-invite" data-part="kind" data-type="caption">
          {messages.messages.spaceInviteCardKind(invite.kind)}
        </span>
      </span>
      <HubButton
        type="button"
        variant="secondary"
        size="sm"
        onClick={() => openScopedSpaceJoin(accountId, invite.link, navigate)}
      >
        {messages.scopedSpaces.join}
      </HubButton>
    </div>
  );
}
