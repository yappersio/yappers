import { Search, Settings } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { ScopedChannelMode } from "../../bridge/scopedChannelAccessBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedChannelSearchPanel } from "./ScopedChannelSearchPanel";
import { ScopedChannelTimeline } from "./ScopedChannelTimeline";
import { ScopedComposer } from "./ScopedComposer";
import { loadOlderScopedChannelMessages, loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { markScopedChannelReadIfNewest } from "./scopedSpaceActions";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/** Hosts the selected channel's timeline, its own search panel and the composer, and marks the channel read up to the newest visible message while it is showing the latest page (ADR 0055 plan slice S7b2b, brief item 5; search added in S7b2d, brief item 1). `entry` is read by the `ScopedSpacesRoute` container from the query store and passed down so this stays presentational. ADR 0055 plan slice S36c: `mode` is how the local account may use the channel -- a read-only channel's composer is disabled with a note -- and `onOpenChannelSettings`, set only for an account holding `manage_channels`, toggles the route's channel settings panel. */
export function ScopedChannelView({
  accountId,
  spaceId,
  channelId,
  channelName,
  mode,
  entry,
  channelSettingsOpen,
  onOpenChannelSettings,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  channelName: string;
  mode: ScopedChannelMode;
  entry: ScopedQueryEntry | null;
  channelSettingsOpen: boolean;
  onOpenChannelSettings: (() => void) | null;
}) {
  const { messages } = useI18n();
  const data = entry?.kind === "messages" ? entry : null;
  const messageList = data?.messages ?? [];
  const phase = scopedListPhase(entry, messageList.length);
  const lastMarkedRef = useRef<string | null>(null);
  const newestOperationId = messageList[0]?.createOperationId ?? null;
  const [searchOpen, setSearchOpen] = useState(false);

  useEffect(() => {
    lastMarkedRef.current = null;
    // A search panel is scoped to the channel that opened it; switching
    // channels closes it rather than silently reusing it for the new one.
    setSearchOpen(false);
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
          <div className="scoped-channel-view-content">
            <div className="scoped-channel-view-toolbar">
              <HubButton
                type="button"
                variant="quiet"
                size="compact"
                aria-pressed={searchOpen}
                onClick={() => setSearchOpen((open) => !open)}
              >
                <Search aria-hidden="true" size={14} />
                {searchOpen ? messages.scopedSpaces.searchClose : messages.scopedSpaces.searchOpen}
              </HubButton>
              {onOpenChannelSettings !== null && (
                <HubButton
                  type="button"
                  variant="quiet"
                  size="compact"
                  aria-pressed={channelSettingsOpen}
                  onClick={onOpenChannelSettings}
                >
                  <Settings aria-hidden="true" size={14} />
                  {messages.scopedSpaces.channelSettings}
                </HubButton>
              )}
            </div>
            {searchOpen ? (
              <ScopedChannelSearchPanel
                accountId={accountId}
                spaceId={spaceId}
                channelId={channelId}
                channelName={channelName}
                onClose={() => setSearchOpen(false)}
              />
            ) : (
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
            )}
          </div>
          <ScopedComposer
            spaceId={spaceId}
            channelId={channelId}
            channelName={channelName}
            readOnly={mode === "read_only"}
          />
        </>
      )}
    </div>
  );
}
