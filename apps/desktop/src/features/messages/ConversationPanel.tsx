import { useLocation } from "react-router";
import { buildConversationRoute } from "../../app/router/routeDescriptors";
import { showDmMessage } from "./dmJump";
import { conversationStore } from "./conversationStore";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { History, RotateCcw, TriangleAlert, type LucideIcon } from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import type {
  AppSnapshot,
  ContactSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useStageComposer } from "../../app/shell/StageFrame";
import { friendName } from "../people/personName";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useSendFollow } from "../composer/useSendFollow";
import { visiblePendingRows } from "../../state/sendQueue";
import { dmCallLogStore, loadDmCallLog, useDmCallLog } from "./calls/dmCallLogStore";
import { useDmPlaceholders } from "./dmPlaceholderStore";
import {
  conversationKey,
  useConversationEntry,
} from "./conversationStore";
import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { useDeliveryProjection } from "./deliveryProjector";
import {
  directSendKey,
  directSendQueue,
  onDirectSent,
  pendingDirectMessage,
  useDirectPendingRows,
  useDirectSendAliases,
  useDirectSendStatus,
} from "./directSendQueue";
import { useDmHistorySync } from "./dmHistorySyncStore";
import { endDmHighlight, useDmHighlight } from "./dmJump";
import { MessageComposer } from "./MessageComposer";
import { DmPokeLine } from "./DmPokeLine";
import { HistoryApprovalCard } from "./historyRequest/HistoryApprovalCard";
import { HistoryRestoreHint } from "./historyRequest/HistoryRestoreHint";
import { compareDecimalStrings } from "./messagesModel";
import { MessageTimeline } from "./MessageTimeline";
import { LockedChatGate } from "../chatLock/LockedChatGate";
import { DmPinnedYappsStrip } from "../webxdc/PinnedYappsStrip";
import { useChatLockHides } from "../chatLock/chatLockStore";

/** Skeleton groups while the first page loads (design-system 10.2 and 10.9: eight, in the final geometry). */
const SKELETON_GROUPS = 8;

const NO_RESPONSES: Record<string, PacketDeliveryResponse> = {};

/** The one line over the top of the history, and the action it offers (if any). */
interface ConversationNotice {
  icon: ReactNode;
  text: string;
  /** A notice that asks nothing of the reader: no action, and an icon that is not a warning. */
  quiet?: true;
  action?: { label: string; onClick(): void; busy?: boolean };
}

function noticeIcon(Icon: LucideIcon): ReactNode {
  return (
    <Icon
      aria-hidden="true"
      focusable={false}
      data-scope="messages-conversation"
      data-part="notice-icon"
      className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-icon"
    />
  );
}

/**
 * One direct conversation: the timeline, the composer and the region's
 * states (design-system 10.1), on the shared chat surface
 * (`data-chat-surface`), so each look draws it exactly as its Space channel.
 * A notice is a one-line overlay at the top of the history, on the stage and
 * in a Canvas panel alike; on the stage the shell learns about the composer.
 * As a channel does, it publishes the composer's height
 * (`--space-composer-block`) for the looks whose composer floats over the
 * history. The reader's messages the conversation does not hold yet show
 * as pending rows at its newest end (`directSendQueue.ts`). While this
 * device pulls the history of the account's other devices, the notice line
 * says so (with how far along), when no other notice needs the line.
 */
export const ConversationPanel = memo(function ConversationPanel({
  accountId,
  contact,
  canonicalRevision,
  onSnapshot,
  placement,
  readEnabled = true,
  searchQuery = "",
  onSearchCount,
}: {
  accountId: string;
  contact: ContactSnapshot;
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
  placement: "stage" | "panel";
  readEnabled?: boolean;
  /** Searches only messages already loaded on this device; no DM search bridge exists. */
  searchQuery?: string;
  onSearchCount?(count: number): void;
}) {
  const { messages, localeTag } = useI18n();
  const notificationLocation = useLocation();
  const consumedNotificationJump = useRef<string | null>(null);
  const text = messages.messages;
  const key = conversationKey(accountId, contact.accountId);
  // #173: a locked chat's own pane or route raises the gate while the session is closed, and
  // redraws the chat the moment the gate passes.
  const locked = useChatLockHides(`dm:${contact.accountId}`);
  const entry = useConversationEntry(key);
  const profileName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.profile?.displayName ?? null
      : null,
  );
  // As in Spaces: the reader's own name, else "You".
  const selfName =
    profileName !== null && profileName.trim().length > 0 ? profileName : text.authorYou;
  const peerName = friendName(contact, messages);
  const restoredAtMs = useCanonicalStore((state) =>
    state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.restoredAtMs ?? null)
      : null,
  );
  const [projectionGeneration, setProjectionGeneration] = useState(0);
  const [sendSession, setSendSession] = useState<{
    peerAccountId: string;
    responses: Record<string, PacketDeliveryResponse>;
  }>({ peerAccountId: contact.accountId, responses: {} });
  const deliveryQuery = useDeliveryProjection(
    accountId,
    contact.accountId,
    canonicalRevision,
    projectionGeneration,
    entry.messages,
  );
  const onStage = placement === "stage";
  const ready =
    entry.status === "ready" || entry.status === "refreshing";
  useStageComposer(onStage && ready);

  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = root.current;
    const composer = element?.querySelector<HTMLElement>(
      '[data-scope="space-composer"][data-part="root"]',
    );
    if (element === null || composer === null || composer === undefined) return undefined;
    const publish = () =>
      element.style.setProperty("--space-composer-block", `${composer.offsetHeight}px`);
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(composer);
    return () => observer.disconnect();
  }, [ready]);

  useEffect(() => {
    setProjectionGeneration(0);
    setSendSession({ peerAccountId: contact.accountId, responses: {} });
    void conversationQueryAdapter.open(accountId, contact.accountId);
    return () => {
      conversationQueryAdapter.close(accountId, contact.accountId);
    };
  }, [accountId, contact.accountId]);

  // This device's calls with the friend: read when the conversation opens, grown by each call end.
  const calls = useDmCallLog(contact.accountId);
  useEffect(() => {
    void loadDmCallLog(dmCallLogStore, contact.accountId);
  }, [contact.accountId]);
  // The friend's DMs that need a newer Yappers: read with every newest-page load.
  const placeholders = useDmPlaceholders(key);
  // History this device is still pulling from the account's other devices.
  const historySync = useDmHistorySync(accountId);
  const percent = useMemo(() => new Intl.NumberFormat(localeTag, { style: "percent" }), [localeTag]);

  const markVisibleIncoming = useCallback(
    (archiveSeq: string) => {
      if (!readEnabled || searchQuery.trim().length > 0) return;
      if (
        entry.read.status === "pending" ||
        (entry.readThroughSeq !== null &&
          compareDecimalStrings(archiveSeq, entry.readThroughSeq) <= 0)
      ) {
        return;
      }
      void conversationQueryAdapter.markVisibleRead(
        accountId,
        contact.accountId,
        archiveSeq,
      );
    },
    [accountId, contact.accountId, entry.read.status, entry.readThroughSeq, readEnabled, searchQuery],
  );

  // A confirmed send of this conversation: its snapshot, and its tick at once.
  useEffect(
    () =>
      onDirectSent((target, response: PacketDeliveryResponse) => {
        if (target.accountId !== accountId || target.peerAccountId !== contact.accountId) return;
        if (response.snapshot !== null) onSnapshot(response.snapshot);
        setSendSession((current) => {
          const responses = current.peerAccountId === contact.accountId ? current.responses : {};
          const next = { ...responses, [response.deliveryId]: response };
          const keys = Object.keys(next);
          if (keys.length > 50) delete next[keys[0]];
          return { peerAccountId: contact.accountId, responses: next };
        });
        setProjectionGeneration((generation) => generation + 1);
      }),
    [accountId, contact.accountId, onSnapshot],
  );

  // The sends the conversation does not hold yet, until it does.
  const pendingRows = useDirectPendingRows(accountId, contact.accountId);
  const sendStatus = useDirectSendStatus();
  const sendAliases = useDirectSendAliases();
  const deliveryIds = useMemo(
    () => new Set(entry.messages.map((message) => message.deliveryId)),
    [entry.messages],
  );
  const shownRows = visiblePendingRows(pendingRows, sendStatus, deliveryIds);
  // Only a row coming or going changes the timeline's messages (never a status change alone).
  const shownKey = shownRows.map((row) => row.localId).join(" ");
  const pending = useMemo(
    () => shownRows.map(pendingDirectMessage),
    // `shownRows` follows `shownKey`.
    [shownKey],
  );
  useEffect(() => {
    directSendQueue.settle(directSendKey(accountId, contact.accountId), deliveryIds);
  }, [accountId, contact.accountId, deliveryIds]);

  const refreshDelivery = useCallback(
    () => setProjectionGeneration((generation) => generation + 1),
    [],
  );
  const loadOlder = useCallback(
    () => conversationQueryAdapter.loadOlder(accountId, contact.accountId),
    [accountId, contact.accountId],
  );
  const loadNewer = useCallback(
    () => conversationQueryAdapter.loadNewer(accountId, contact.accountId),
    [accountId, contact.accountId],
  );
  const jumpToNewest = useCallback(
    async () => {
      const handled = await conversationQueryAdapter.returnToNewest(accountId, contact.accountId);
      return handled && conversationStore.getState().entries[key]?.window.mode === "tail";
    },
    [accountId, contact.accountId, key],
  );
  const { followRequest, showNewest: returnToNewest } = useSendFollow(
    directSendQueue, directSendKey(accountId, contact.accountId),
  );
  const subscribeToSendConfirmation = useCallback((listener: () => void) => onDirectSent((target) => {
    if (target.accountId === accountId && target.peerAccountId === contact.accountId) listener();
  }), [accountId, contact.accountId]);
  const retryHistory = () => {
    if (entry.window.mode === "archive") returnToNewest();
    else void conversationQueryAdapter.loadNewest(accountId, contact.accountId);
  };
  // "Show in chat" from the shared-content panel: the DM to highlight, and the way back from the
  // older stretch it may have opened.
  const highlightKey = useDmHighlight(key);
  useEffect(() => {
    const delivery = (notificationLocation.state as { jumpToDeliveryId?: unknown } | null)?.jumpToDeliveryId;
    if (typeof delivery !== "string" || !/^[a-f0-9]{32}$/.test(delivery) || notificationLocation.pathname !== buildConversationRoute(contact.accountId)
      || entry.status !== "ready" || conversationStore.getState().entries[key]?.status !== "ready" || consumedNotificationJump.current === `${notificationLocation.key}:${delivery}`) return;
    consumedNotificationJump.current = `${notificationLocation.key}:${delivery}`;
    void showDmMessage(accountId, contact.accountId, delivery);
  }, [notificationLocation, accountId, contact.accountId, entry.status, key]);
  const endHighlight = useCallback(
    (deliveryId: string) => endDmHighlight(key, deliveryId),
    [key],
  );
  const query = searchQuery.trim().toLocaleLowerCase(localeTag);
  // The pinned Yapps strip reads the pinned list again whenever a loaded message's pin changes.
  const pinsKey = useMemo(
    () => entry.messages.filter((message) => message.pinned === true).map((message) => message.deliveryId).join(","),
    [entry.messages],
  );
  const filteredMessages = useMemo(() => query.length === 0 ? entry.messages : entry.messages.filter((row) => row.text.toLocaleLowerCase(localeTag).includes(query)), [entry.messages, localeTag, query]);
  useEffect(() => { onSearchCount?.(filteredMessages.length); }, [filteredMessages.length, onSearchCount]);

  if (entry.status === "idle" || entry.status === "loading") {
    return (
      <div
        data-scope="messages-conversation"
        data-part="loading"
        className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-loading"
      >
        <HubLoading size="panel" label={text.loadingHistory}>
          {Array.from({ length: SKELETON_GROUPS }, (_, index) => (
            <div key={index} data-scope="messages-conversation" data-part="skeleton-group" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-skeleton-group">
              <HubSkeleton shape="circle" />
              <span data-scope="messages-conversation" data-part="skeleton-lines" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-skeleton-lines">
                <HubSkeleton width="short" />
                <HubSkeleton width={index % 3 === 0 ? "long" : "medium"} />
              </span>
            </div>
          ))}
        </HubLoading>
      </div>
    );
  }

  if (entry.status === "error") {
    const code = entry.errorCode ?? "message_history_failed";
    return (
      <div data-scope="messages-conversation" data-part="error" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-error">
        <HubEmptyState
          kind="error"
          size="panel"
          title={text.historyFailedTitle}
          description={text.historyFailed(code)}
          actions={
            <HubButton
              type="button"
              variant="secondary"
              icon={<RotateCcw aria-hidden="true" />}
              onClick={retryHistory}
            >
              {text.retryHistory}
            </HubButton>
          }
        />
      </div>
    );
  }

  // One notice at a time, a compact line over the top of the history that
  // reserves nothing and moves nothing (8.1, the orchestrator's notice rule).
  const notice: ConversationNotice | null =
    entry.errorCode !== null
      ? {
          icon: noticeIcon(TriangleAlert),
          text: text.historyRefreshFailed(entry.errorCode),
          action: { label: text.retryHistory, onClick: retryHistory },
        }
      : deliveryQuery.failedAtMs !== null
        ? {
            icon: noticeIcon(TriangleAlert),
            // A retry keeps the notice up and says so; it leaves once a read succeeds.
            text:
              deliveryQuery.status === "degraded"
                ? text.deliveryRefreshFailed(
                    new Intl.DateTimeFormat(localeTag, { timeStyle: "short" }).format(
                      deliveryQuery.failedAtMs,
                    ),
                  )
                : text.deliveryRefreshRetrying,
            action: {
              label: text.retryDeliveryFacts,
              onClick: refreshDelivery,
              busy: deliveryQuery.status !== "degraded",
            },
          }
        : entry.window.mode === "archive"
          ? {
              icon: noticeIcon(History),
              text: messages.sharedContent.viewingOlder,
              action: { label: messages.sharedContent.backToNewest, onClick: returnToNewest },
            }
          : historySync !== null
            ? {
                icon: (
                  <span
                    data-scope="messages-conversation"
                    data-part="notice-icon"
                    className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-icon"
                  >
                    <HubSpinner size={12} />
                  </span>
                ),
                text: text.historySyncing(percent.format(historySync.percent / 100)),
                quiet: true,
              }
            : null;

  // #173: a locked chat's own route or pane raises the gate instead of drawing the redacted page.
  if (locked) {
    return <LockedChatGate chat={`dm:${contact.accountId}`} name={peerName} />;
  }

  return (
    <div
      ref={root}
      data-scope="messages-conversation"
      data-part="root"
      data-placement={placement}
      data-dm-peer={contact.accountId}
      data-chat-surface=""
      data-empty={
        entry.messages.length === 0 && entry.nextBeforeSeq === null ? "" : undefined
      }
      aria-busy={entry.status === "refreshing" || undefined} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-root"
    >
      <div data-scope="messages-conversation" data-part="timeline" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-timeline">
        {notice !== null && (
          <p data-scope="messages-conversation" data-part="notice" data-type="caption" data-quiet={notice.quiet ? "" : undefined} role="status" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice">
            {notice.icon}
            <HubTooltip kind="truncation" label={notice.text}><span data-scope="messages-conversation" data-part="notice-text" data-truncate="" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-text">
              {notice.text}
            </span></HubTooltip>
            {notice.action !== undefined && (
              <button
                type="button"
                data-scope="messages-conversation"
                data-part="notice-action"
                disabled={notice.action.busy}
                onClick={notice.action.onClick} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-action"
              >
                {notice.action.label}
              </button>
            )}
          </p>
        )}
        <DmPinnedYappsStrip
          peerAccountId={contact.accountId}
          peerName={peerName}
          selfName={selfName}
          pinsKey={pinsKey}
        />
        <HistoryRestoreHint
          accountId={accountId}
          peerAccountId={contact.accountId}
          name={peerName}
          restoredAtMs={restoredAtMs}
        />
        <MessageTimeline
          scopeKey={`dm:${placement}:${key}`}
          accountId={accountId}
          selfName={selfName}
          peer={{ accountId: contact.accountId, name: peerName, friend: contact.state === "accepted",
            bot: contact.profile?.automated === true, ai: contact.profile?.aiOperated === true }}
          messages={filteredMessages}
          pending={query.length > 0 || entry.window.mode === "archive" ? [] : pending}
          rowKeys={sendAliases}
          nextBeforeSeq={query.length > 0 ? null : entry.nextBeforeSeq}
          readThroughSeq={entry.readThroughSeq}
          readThroughCreatedAtMs={entry.readThroughCreatedAtMs}
          olderStatus={entry.older.status}
          olderErrorCode={entry.older.status === "error" ? entry.older.code : null}
          onLoadOlder={loadOlder}
          onVisibleIncoming={markVisibleIncoming}
          sendResponses={
            sendSession.peerAccountId === contact.accountId
              ? sendSession.responses
              : NO_RESPONSES
          }
          activityItems={deliveryQuery.items}
          onDeliveryChanged={refreshDelivery}
          calls={query.length > 0 ? [] : calls}
          placeholders={query.length > 0 ? [] : placeholders}
          onLoadNewer={entry.window.mode === "archive" ? loadNewer : undefined}
          newerStatus={entry.newestStrategy === "newer" ? "loading" :
            entry.newestFailureStrategy === "newer" && entry.errorCode !== null ? "error" : "idle"}
          onJumpToNewest={jumpToNewest}
          followRequest={followRequest}
          subscribeToSendConfirmation={subscribeToSendConfirmation}
          highlightKey={highlightKey}
          onHighlightEnd={endHighlight}
        />
      </div>
      <HistoryApprovalCard
        accountId={accountId}
        peerAccountId={contact.accountId}
        name={peerName}
      />
      <DmPokeLine peerAccountId={contact.accountId} peerName={peerName} />
      <MessageComposer
        accountId={accountId}
        peerAccountId={contact.accountId}
        peerName={peerName}
      />
    </div>
  );
});
