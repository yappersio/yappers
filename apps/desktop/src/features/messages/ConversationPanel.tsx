import { RotateCcw } from "lucide-react";
import { useCallback, useEffect, useRef } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import {
  conversationKey,
  useConversationEntry,
} from "./conversationStore";
import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { compareDecimalStrings } from "./messagesModel";
import { MessageTimeline } from "./MessageTimeline";

export function ConversationPanel({
  accountId,
  contact,
  canonicalRevision,
}: {
  accountId: string;
  contact: ContactSnapshot;
  canonicalRevision: number;
}) {
  const { messages } = useI18n();
  const key = conversationKey(accountId, contact.accountId);
  const entry = useConversationEntry(key);
  const lastRefreshRevision = useRef(-1);

  useEffect(() => {
    lastRefreshRevision.current = canonicalRevision;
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
      aria-busy={entry.status === "refreshing" || undefined}
    >
      {entry.errorCode !== null && (
        <div className="message-history-degraded" role="alert">
          {messages.messages.historyRefreshFailed}
        </div>
      )}
      <MessageTimeline
        messages={entry.messages}
        nextBeforeSeq={entry.nextBeforeSeq}
        readThroughSeq={entry.readThroughSeq}
        olderStatus={entry.older.status}
        onLoadOlder={() =>
          conversationQueryAdapter.loadOlder(accountId, contact.accountId)
        }
        onVisibleIncoming={markVisibleIncoming}
      />
    </div>
  );
}
