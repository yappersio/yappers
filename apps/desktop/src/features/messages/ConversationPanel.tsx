import { History, RotateCcw, TriangleAlert } from "lucide-react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import type {
  AppSnapshot,
  ContactSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useStageComposer } from "../../app/shell/StageFrame";
import { shortId } from "../../shared/format/shortId";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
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
import { endDmHighlight, useDmHighlight } from "./dmJump";
import { MessageComposer } from "./MessageComposer";
import { compareDecimalStrings } from "./messagesModel";
import { MessageTimeline } from "./MessageTimeline";

/** Skeleton groups while the first page loads (design-system 10.2 and 10.9: eight, in the final geometry). */
const SKELETON_GROUPS = 8;

const NO_RESPONSES: Record<string, PacketDeliveryResponse> = {};

/**
 * One direct conversation: the timeline, the composer and the region's
 * states (design-system 10.1), on the shared chat surface
 * (`data-chat-surface`), so each look draws it exactly as its Space channel.
 * A notice is a one-line overlay at the top of the history, on the stage and
 * in a Canvas panel alike; on the stage the shell learns about the composer.
 * As a channel does, it publishes the composer's height
 * (`--space-composer-block`) for the looks whose composer floats over the
 * history. The reader's messages the conversation does not hold yet show
 * as pending rows at its newest end (`directSendQueue.ts`).
 */
export const ConversationPanel = memo(function ConversationPanel({
  accountId,
  contact,
  canonicalRevision,
  onSnapshot,
  placement,
}: {
  accountId: string;
  contact: ContactSnapshot;
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
  placement: "stage" | "panel";
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.messages;
  const key = conversationKey(accountId, contact.accountId);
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
  const peerName = contact.profile?.displayName ?? shortId(contact.accountId);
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

  const markVisibleIncoming = useCallback(
    (archiveSeq: string) => {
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
    [accountId, contact.accountId, entry.read.status, entry.readThroughSeq],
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
    () => void conversationQueryAdapter.loadOlder(accountId, contact.accountId),
    [accountId, contact.accountId],
  );
  const retryHistory = () =>
    void conversationQueryAdapter.loadNewest(accountId, contact.accountId);
  // "Show in chat" from the shared-content panel: the DM to highlight, and the way back from the
  // older stretch it may have opened.
  const highlightKey = useDmHighlight(key);
  const endHighlight = useCallback(
    (deliveryId: string) => endDmHighlight(key, deliveryId),
    [key],
  );
  const returnToNewest = () =>
    void conversationQueryAdapter.returnToNewest(accountId, contact.accountId);

  if (entry.status === "idle" || entry.status === "loading") {
    return (
      <div
        data-scope="messages-conversation"
        data-part="loading"
        role="status"
        aria-label={text.loadingHistory} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-loading"
      >
        {Array.from({ length: SKELETON_GROUPS }, (_, index) => (
          <div key={index} data-scope="messages-conversation" data-part="skeleton-group" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-skeleton-group">
            <HubSkeleton shape="avatar" />
            <span data-scope="messages-conversation" data-part="skeleton-lines" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-skeleton-lines">
              <HubSkeleton width="short" />
              <HubSkeleton width={index % 3 === 0 ? "long" : "medium"} />
            </span>
          </div>
        ))}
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
  const notice =
    entry.errorCode !== null
      ? {
          Icon: TriangleAlert,
          text: text.historyRefreshFailed(entry.errorCode),
          action: text.retryHistory,
          onAction: retryHistory,
        }
      : deliveryQuery.failedAtMs !== null
        ? {
            Icon: TriangleAlert,
            // A retry keeps the notice up and says so; it leaves once a read succeeds.
            text:
              deliveryQuery.status === "degraded"
                ? text.deliveryRefreshFailed(
                    new Intl.DateTimeFormat(localeTag, { timeStyle: "short" }).format(
                      deliveryQuery.failedAtMs,
                    ),
                  )
                : text.deliveryRefreshRetrying,
            action: text.retryDeliveryFacts,
            onAction: refreshDelivery,
            busy: deliveryQuery.status !== "degraded",
          }
        : entry.window.mode === "archive"
          ? {
              Icon: History,
              text: messages.sharedContent.viewingOlder,
              action: messages.sharedContent.backToNewest,
              onAction: returnToNewest,
            }
          : null;

  return (
    <div
      ref={root}
      data-scope="messages-conversation"
      data-part="root"
      data-placement={placement}
      data-chat-surface=""
      data-empty={
        entry.messages.length === 0 && entry.nextBeforeSeq === null ? "" : undefined
      }
      aria-busy={entry.status === "refreshing" || undefined} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-root"
    >
      <div data-scope="messages-conversation" data-part="timeline" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-timeline">
        {notice !== null && (
          <p data-scope="messages-conversation" data-part="notice" data-type="caption" role="status" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice">
            <notice.Icon
              aria-hidden="true"
              focusable={false}
              data-scope="messages-conversation"
              data-part="notice-icon" className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-icon"
            />
            <span data-scope="messages-conversation" data-part="notice-text" data-truncate="" title={notice.text} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-text">
              {notice.text}
            </span>
            <button
              type="button"
              data-scope="messages-conversation"
              data-part="notice-action"
              disabled={"busy" in notice && notice.busy}
              onClick={notice.onAction} className="hub-has-scope hub-scope-messages-conversation hub-has-part hub-part-notice-action"
            >
              {notice.action}
            </button>
          </p>
        )}
        <MessageTimeline
          scopeKey={key}
          accountId={accountId}
          selfName={selfName}
          peer={{ accountId: contact.accountId, name: peerName }}
          messages={entry.messages}
          pending={pending}
          rowKeys={sendAliases}
          nextBeforeSeq={entry.nextBeforeSeq}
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
          calls={calls}
          placeholders={placeholders}
          highlightKey={highlightKey}
          onHighlightEnd={endHighlight}
        />
      </div>
      <MessageComposer
        accountId={accountId}
        peerAccountId={contact.accountId}
        peerName={peerName}
      />
    </div>
  );
});
