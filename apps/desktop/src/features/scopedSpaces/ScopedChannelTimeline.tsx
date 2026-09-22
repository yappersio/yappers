import { useEffect, useRef } from "react";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";

import { ScopedMessageRow } from "./ScopedMessageRow";
import { chronologicalScopedMessages } from "./scopedSpaceViewModel";

const LOAD_OLDER_SCROLL_THRESHOLD_PX = 48;
const NEAR_BOTTOM_THRESHOLD_PX = 24;

/** Newest-first message pages rendered oldest-to-newest top-to-bottom, loading an older page when the user scrolls to the top of what is loaded (ADR 0055 plan slice S7b2b, brief item 5). Stays pinned to the newest message on new data while the reader is already at the bottom, and restores the reader's exact scroll offset after an older page is prepended so the message they were looking at does not jump. */
export function ScopedChannelTimeline({
  accountId,
  spaceId,
  channelId,
  channelName,
  messages: channelMessages,
  hasOlder,
  loadingOlder,
  onLoadOlder,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  channelName: string;
  messages: readonly ScopedMessage[];
  hasOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder(): void;
}) {
  const { localeTag, messages: catalog } = useI18n();
  const scrollRef = useRef<HTMLDivElement>(null);
  const scopeRef = useRef("");
  const nearBottomRef = useRef(true);
  const pendingOlderRestoreRef = useRef<{ height: number; top: number } | null>(null);
  const scopeKey = `${spaceId}:${channelId}`;
  const ordered = chronologicalScopedMessages(channelMessages);

  useEffect(() => {
    const element = scrollRef.current;
    const changedScope = scopeRef.current !== scopeKey;
    scopeRef.current = scopeKey;
    if (element === null || pendingOlderRestoreRef.current !== null) return;
    if (!changedScope && !nearBottomRef.current) return;
    const frame = requestAnimationFrame(() => {
      const current = scrollRef.current;
      if (current !== null) {
        current.scrollTop = current.scrollHeight;
        nearBottomRef.current = true;
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [scopeKey, ordered.length]);

  useEffect(() => {
    const pending = pendingOlderRestoreRef.current;
    const element = scrollRef.current;
    if (pending === null || element === null) return;
    pendingOlderRestoreRef.current = null;
    element.scrollTop = pending.top + (element.scrollHeight - pending.height);
  }, [ordered.length]);

  function requestOlder() {
    if (!hasOlder || loadingOlder) return;
    const element = scrollRef.current;
    if (element !== null) {
      pendingOlderRestoreRef.current = {
        height: element.scrollHeight,
        top: element.scrollTop,
      };
    }
    onLoadOlder();
  }

  function handleScroll() {
    const element = scrollRef.current;
    if (element === null) return;
    nearBottomRef.current =
      element.scrollHeight - element.scrollTop - element.clientHeight <=
      NEAR_BOTTOM_THRESHOLD_PX;
    if (element.scrollTop <= LOAD_OLDER_SCROLL_THRESHOLD_PX) {
      requestOlder();
    }
  }

  return (
    <div
      ref={scrollRef}
      className="scoped-channel-timeline"
      tabIndex={-1}
      aria-label={catalog.scopedSpaces.timelineLabel(channelName)}
      onScroll={handleScroll}
    >
      {hasOlder && (
        <button
          type="button"
          className="scoped-load-older"
          disabled={loadingOlder}
          onClick={requestOlder}
        >
          {loadingOlder ? catalog.scopedSpaces.loadingOlder : catalog.scopedSpaces.loadOlder}
        </button>
      )}
      {ordered.length === 0 ? (
        <p className="scoped-channel-timeline-empty">{catalog.scopedSpaces.timelineEmpty}</p>
      ) : (
        <ol>
          {ordered.map((message) => (
            <ScopedMessageRow
              key={message.messageId}
              accountId={accountId}
              spaceId={spaceId}
              channelId={channelId}
              message={message}
              timestamp={formatDateTime(message.createdAtMs, localeTag)}
            />
          ))}
        </ol>
      )}
    </div>
  );
}
