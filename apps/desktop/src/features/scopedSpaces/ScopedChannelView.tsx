import { useEffect, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedChannelTimeline } from "./ScopedChannelTimeline";
import { ScopedComposer } from "./ScopedComposer";
import { loadOlderScopedChannelMessages, loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { markScopedChannelReadIfNewest } from "./scopedSpaceActions";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/** Hosts the selected channel's timeline and composer, and marks the channel read up to the newest visible message while it is showing the latest page (ADR 0055 plan slice S7b2b, brief item 5). `entry` is read by the `ScopedSpacesRoute` container from the query store and passed down so this stays presentational. */
export function ScopedChannelView({
  accountId,
  spaceId,
  channelId,
  channelName,
  entry,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  channelName: string;
  entry: ScopedQueryEntry | null;
}) {
  const { messages } = useI18n();
  const data = entry?.kind === "messages" ? entry : null;
  const messageList = data?.messages ?? [];
  const phase = scopedListPhase(entry, messageList.length);
  const lastMarkedRef = useRef<string | null>(null);
  const newestOperationId = messageList[0]?.createOperationId ?? null;

  useEffect(() => {
    lastMarkedRef.current = null;
  }, [spaceId, channelId]);

  const entryStatus = entry?.status ?? null;

  useEffect(() => {
    if (entryStatus === null || entryStatus === "loading" || entryStatus === "error") return;
    if (document.visibilityState !== "visible") return;
    void markScopedChannelReadIfNewest(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      newestOperationId,
      lastMarkedRef.current,
    ).then((marked) => {
      lastMarkedRef.current = marked;
    });
  }, [spaceId, channelId, entryStatus, newestOperationId]);

  return (
    <div className="scoped-channel-view">
      {phase === "loading" && (
        <div
          className="scoped-channel-view-loading"
          role="status"
          aria-label={messages.scopedSpaces.timelineLoading}
        >
          <HubSkeleton width="long" />
          <HubSkeleton width="medium" />
          <HubSkeleton width="long" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.timelineErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubButton
            type="button"
            onClick={() => void loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId)}
          >
            {messages.scopedSpaces.retry}
          </HubButton>
        </HubEmptyState>
      )}

      {(phase === "empty" || phase === "ready") && (
        <>
          {entry?.status === "error" && messageList.length > 0 && (
            <div className="scoped-channel-view-degraded" role="alert">
              {messages.scopedSpaces.errorMessage(entry.errorCode)}
            </div>
          )}
          <ScopedChannelTimeline
            accountId={accountId}
            spaceId={spaceId}
            channelId={channelId}
            channelName={channelName}
            messages={messageList}
            hasOlder={data?.nextCursor !== null && data?.nextCursor !== undefined}
            loadingOlder={entry?.status === "loadingMore"}
            onLoadOlder={() =>
              void loadOlderScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId)
            }
          />
          <ScopedComposer spaceId={spaceId} channelId={channelId} channelName={channelName} />
        </>
      )}
    </div>
  );
}
