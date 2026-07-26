import { RotateCcw } from "lucide-react";
import { memo, useCallback, useEffect, useRef, useState } from "react";

import type {
  AppSnapshot,
  ContactSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import {
  conversationKey,
  useConversationEntry,
} from "./conversationStore";
import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { useDeliveryProjection } from "./deliveryProjector";
import { MessageComposer } from "./MessageComposer";
import { compareDecimalStrings } from "./messagesModel";
import { MessageTimeline } from "./MessageTimeline";

export const ConversationPanel = memo(function ConversationPanel({
  accountId,
  contact,
  canonicalRevision,
  onSnapshot,
}: {
  accountId: string;
  contact: ContactSnapshot;
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const renderCount = useRef(0);
  renderCount.current += 1;
  const key = conversationKey(accountId, contact.accountId);
  const entry = useConversationEntry(key);
  const lastRefreshRevision = useRef(-1);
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

  useEffect(() => {
    lastRefreshRevision.current = canonicalRevision;
    setProjectionGeneration(0);
    setSendSession({ peerAccountId: contact.accountId, responses: {} });
    void conversationQueryAdapter.loadNewest(accountId, contact.accountId);
  }, [accountId, contact.accountId]);

  useEffect(() => {
    if (
      entry.status === "ready" &&
      canonicalRevision > entry.revision &&
      canonicalRevision > lastRefreshRevision.current
    ) {
      lastRefreshRevision.current = canonicalRevision;
      void conversationQueryAdapter.loadNewest(accountId, contact.accountId);
    }
  }, [
    accountId,
    canonicalRevision,
    contact.accountId,
    entry.revision,
    entry.status,
  ]);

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
    [
      accountId,
      contact.accountId,
      entry.read.status,
      entry.readThroughSeq,
    ],
  );

  const handleSent = useCallback(
    (response: PacketDeliveryResponse) => {
      if (response.snapshot !== null) onSnapshot(response.snapshot);
      setSendSession((current) => {
        const responses =
          current.peerAccountId === contact.accountId
            ? current.responses
            : {};
        const next = {
          ...responses,
          [response.deliveryId]: response,
        };
        const keys = Object.keys(next);
        if (keys.length > 50) delete next[keys[0]];
        return { peerAccountId: contact.accountId, responses: next };
      });
      setProjectionGeneration((generation) => generation + 1);
      void conversationQueryAdapter.loadNewest(
        accountId,
        contact.accountId,
      );
    },
    [accountId, contact.accountId, onSnapshot],
  );

  if (entry.status === "idle" || entry.status === "loading") {
    return (
      <div
        className="message-history-loading"
        role="status"
        aria-label={messages.messages.loadingHistory}
      >
        <HubSkeleton shape="panel" />
        <HubSkeleton width="long" />
        <HubSkeleton width="medium" />
      </div>
    );
  }

  if (entry.status === "error") {
    return (
      <div className="message-history-error" role="alert">
        <p>{messages.messages.historyFailed}</p>
        <button
          type="button"
          onClick={() =>
            void conversationQueryAdapter.loadNewest(
              accountId,
              contact.accountId,
            )
          }
        >
          <RotateCcw aria-hidden="true" size={15} />
          {messages.messages.retryHistory}
        </button>
      </div>
    );
  }

  return (
    <div
      className="conversation-panel"
      data-render-count={renderCount.current}
      aria-busy={entry.status === "refreshing" || undefined}
    >
      {entry.errorCode !== null && (
        <div className="message-history-degraded" role="alert">
          {messages.messages.historyRefreshFailed}
        </div>
      )}
      {deliveryQuery.status === "degraded" && (
        <div className="message-history-degraded" role="alert">
          {messages.messages.deliveryRefreshFailed}
        </div>
      )}
      {(deliveryQuery.status === "loading" ||
        deliveryQuery.status === "refreshing") && (
        <div className="message-delivery-refresh" role="status">
          {messages.messages.deliveryRefreshing}
        </div>
      )}
      <MessageTimeline
        scopeKey={key}
        messages={entry.messages}
        nextBeforeSeq={entry.nextBeforeSeq}
        readThroughSeq={entry.readThroughSeq}
        olderStatus={entry.older.status}
        onLoadOlder={() =>
          conversationQueryAdapter.loadOlder(accountId, contact.accountId)
        }
        onVisibleIncoming={markVisibleIncoming}
        sendResponses={
          sendSession.peerAccountId === contact.accountId
            ? sendSession.responses
            : {}
        }
        activityItems={deliveryQuery.items}
        onRetryRequested={() =>
          setProjectionGeneration((generation) => generation + 1)
        }
      />
      <MessageComposer
        peerAccountId={contact.accountId}
        onSent={handleSent}
      />
    </div>
  );
});
