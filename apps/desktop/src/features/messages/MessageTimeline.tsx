import { ArrowDown, ArrowUp, Link2, RotateCcw } from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useNavigate } from "react-router";

import { openScopedSpaceJoin } from "../../app/open-intents/scopedJoinLinkPrefill";
import type {
  ActivityItemSnapshot,
  ConversationMessageSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import {
  chronologicalMessages,
  highestIncomingArchiveSequence,
} from "./messagesModel";
import { DeliveryIndicator } from "./DeliveryIndicator";
import {
  detectSpaceInviteLinkMessage,
  isEmojiOnlyMessage,
  messageGroupPosition,
  type SpaceInviteLinkMessage,
} from "./messagePresentation";
import {
  EMPTY_NEW_MESSAGE_DELTA_STATE,
  observePrependedMessageIdentities,
  reconcileNewMessageDelta,
} from "./newMessageDelta";

interface MessageTimelineProps {
  scopeKey: string;
  accountId: string;
  messages: readonly ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  olderStatus: "idle" | "loading" | "error";
  olderErrorCode: string | null;
  onLoadOlder(): Promise<unknown>;
  onVisibleIncoming(archiveSeq: string): void;
  sendResponses: Record<string, PacketDeliveryResponse>;
  activityItems: readonly ActivityItemSnapshot[];
  onRetryRequested(): void;
}

export function MessageTimeline({
  scopeKey,
  accountId,
  messages: newestFirst,
  nextBeforeSeq,
  readThroughSeq,
  olderStatus,
  olderErrorCode,
  onLoadOlder,
  onVisibleIncoming,
  sendResponses,
  activityItems,
  onRetryRequested,
}: MessageTimelineProps) {
  const { localeTag, messages } = useI18n();
  const timelineRef = useRef<HTMLDivElement>(null);
  const boundaryRef = useRef<HTMLButtonElement>(null);
  const prependAnchor = useRef<{ height: number; top: number } | null>(null);
  const restoreBoundaryFocus = useRef(false);
  const nearBottom = useRef(true);
  const visibilityFrame = useRef<number | null>(null);
  const newMessageDelta = useRef(EMPTY_NEW_MESSAGE_DELTA_STATE);
  const [unseen, setUnseen] = useState(0);
  const chronological = useMemo(
    () => chronologicalMessages(newestFirst),
    [newestFirst],
  );
  const timeFormat = useMemo(
    () => new Intl.DateTimeFormat(localeTag, {
      hour: "2-digit",
      minute: "2-digit",
    }),
    [localeTag],
  );

  const detectVisibleIncoming = useCallback(() => {
    const timeline = timelineRef.current;
    if (timeline === null) return;
    const viewport = timeline.getBoundingClientRect();
    const visible = [...timeline.querySelectorAll<HTMLElement>(
      '[data-message-direction="incoming"]',
    )]
      .filter((element) => {
        const rect = element.getBoundingClientRect();
        return rect.bottom > viewport.top && rect.top < viewport.bottom;
      })
      .map((element) =>
        newestFirst.find(
          (message) => message.archiveSeq === element.dataset.archiveSeq,
        ),
      )
      .filter(
        (message): message is ConversationMessageSnapshot =>
          message !== undefined,
      );
    const archiveSeq = highestIncomingArchiveSequence(visible);
    if (archiveSeq !== null) onVisibleIncoming(archiveSeq);
  }, [newestFirst, onVisibleIncoming]);

  const scheduleVisibleIncoming = useCallback(() => {
    if (visibilityFrame.current !== null) return;
    visibilityFrame.current = window.requestAnimationFrame(() => {
      visibilityFrame.current = null;
      detectVisibleIncoming();
    });
  }, [detectVisibleIncoming]);

  useLayoutEffect(() => {
    const timeline = timelineRef.current;
    if (timeline === null) return;
    const anchor = prependAnchor.current;
    if (anchor !== null) {
      const observed = observePrependedMessageIdentities(
        newMessageDelta.current,
        scopeKey,
        newestFirst,
      );
      newMessageDelta.current = observed;
      setUnseen(observed.unseenIncomingArchiveSeqs.length);
      const delta = timeline.scrollHeight - anchor.height;
      timeline.scrollTop = anchor.top + delta;
      timeline.dataset.anchorDelta = String(
        Math.abs(timeline.scrollTop - anchor.top - delta),
      );
      prependAnchor.current = null;
      if (restoreBoundaryFocus.current) {
        (boundaryRef.current ?? timeline).focus({ preventScroll: true });
        restoreBoundaryFocus.current = false;
      }
      return;
    }
    const scopeChanged = newMessageDelta.current.scopeKey !== scopeKey;
    const transition = reconcileNewMessageDelta(
      newMessageDelta.current,
      scopeKey,
      newestFirst,
      nearBottom.current,
    );
    newMessageDelta.current = transition.state;
    setUnseen(transition.state.unseenIncomingArchiveSeqs.length);
    if (
      scopeChanged ||
      transition.baselineEstablished ||
      transition.state.observedThroughSeq === null
    ) {
      timeline.scrollTop = timeline.scrollHeight;
      nearBottom.current = true;
    } else if (nearBottom.current && transition.archiveAdvanced) {
      timeline.scrollTop = timeline.scrollHeight;
    }
  }, [chronological, newestFirst, scopeKey]);

  useEffect(() => {
    scheduleVisibleIncoming();
    return () => {
      if (visibilityFrame.current !== null) {
        window.cancelAnimationFrame(visibilityFrame.current);
        visibilityFrame.current = null;
      }
    };
  }, [chronological, scheduleVisibleIncoming]);

  function handleScroll() {
    const timeline = timelineRef.current;
    if (timeline === null) return;
    const isAtNewest =
      timeline.scrollHeight - timeline.scrollTop - timeline.clientHeight <= 48;
    nearBottom.current = isAtNewest;
    if (isAtNewest) {
      const transition = reconcileNewMessageDelta(
        newMessageDelta.current,
        scopeKey,
        newestFirst,
        true,
      );
      newMessageDelta.current = transition.state;
      setUnseen(0);
    }
    scheduleVisibleIncoming();
  }

  async function loadOlder() {
    const timeline = timelineRef.current;
    if (timeline === null || olderStatus === "loading") return;
    prependAnchor.current = {
      height: timeline.scrollHeight,
      top: timeline.scrollTop,
    };
    restoreBoundaryFocus.current =
      document.activeElement === boundaryRef.current;
    await onLoadOlder();
  }

  function jumpToNewest() {
    const timeline = timelineRef.current;
    if (timeline === null) return;
    timeline.scrollTop = timeline.scrollHeight;
    nearBottom.current = true;
    newMessageDelta.current = reconcileNewMessageDelta(
      newMessageDelta.current,
      scopeKey,
      newestFirst,
      true,
    ).state;
    setUnseen(0);
  }

  return (
    <div className="message-timeline-shell">
      <div
        ref={timelineRef}
        className="message-timeline"
        onScroll={handleScroll}
        aria-label={messages.messages.timeline}
        tabIndex={-1}
      >
        {nextBeforeSeq !== null && (
          <>
            {olderErrorCode !== null && (
              <p role="alert">
                {messages.messages.olderFailed(olderErrorCode)}
              </p>
            )}
            <button
              ref={boundaryRef}
              className="message-history-boundary"
              type="button"
              onClick={() => void loadOlder()}
              disabled={olderStatus === "loading"}
            >
              {olderStatus === "loading" ? (
                <>
                  <HubSkeleton width="medium" />
                  <span className="hub-visually-hidden">
                    {messages.messages.loadingOlder}
                  </span>
                </>
              ) : (
                <>
                  {olderStatus === "error" ? (
                    <RotateCcw aria-hidden="true" size={15} />
                  ) : (
                    <ArrowUp aria-hidden="true" size={15} />
                  )}
                  {olderStatus === "error"
                    ? messages.messages.retryOlder
                    : messages.messages.loadOlder}
                </>
              )}
            </button>
          </>
        )}
        {chronological.length === 0 ? (
          <p className="messages-empty">{messages.messages.emptyHistory}</p>
        ) : (
          <ol className="message-list">
            {chronological.map((message, index) => {
              const spaceInvite = detectSpaceInviteLinkMessage(message.text);
              return (
                <li
                  key={`${message.deliveryId}:${message.archiveSeq}`}
                  className={`message-row ${message.direction}`}
                  data-message-group={messageGroupPosition(
                    chronological,
                    index,
                  )}
                >
                  <article
                    className="message-bubble"
                    tabIndex={0}
                    data-message-direction={message.direction}
                    data-archive-seq={message.archiveSeq}
                    data-delivery-id={message.deliveryId}
                    data-emoji-only={
                      isEmojiOnlyMessage(message.text) || undefined
                    }
                  >
                    {spaceInvite !== null ? (
                      <SpaceInviteMessageCard
                        accountId={accountId}
                        invite={spaceInvite}
                      />
                    ) : (
                      <p>{message.text}</p>
                    )}
                    <time
                      dateTime={new Date(message.createdAtMs).toISOString()}
                      aria-label={messages.messages.sentAt(
                        timeFormat.format(message.createdAtMs),
                      )}
                    >
                      {timeFormat.format(message.createdAtMs)}
                    </time>
                    {message.direction === "outgoing" && (
                      <DeliveryIndicator
                        message={message}
                        response={sendResponses[message.deliveryId]}
                        activityItems={activityItems}
                        onRetryRequested={onRetryRequested}
                      />
                    )}
                  </article>
                </li>
              );
            })}
          </ol>
        )}
      </div>
      {unseen > 0 && (
        <button
          className="message-jump"
          type="button"
          onClick={jumpToNewest}
        >
          {messages.messages.jumpToNew(unseen)}
          <ArrowDown aria-hidden="true" size={15} />
        </button>
      )}
      {readThroughSeq !== null && (
        <span className="hub-visually-hidden" aria-live="polite">
          {messages.messages.readOnThisDevice(readThroughSeq)}
        </span>
      )}
    </div>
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
    <div className="message-space-invite-card">
      <Link2 aria-hidden="true" size={16} />
      <div className="message-space-invite-copy">
        <strong>{messages.messages.spaceInviteCardTitle}</strong>
        <span>{messages.messages.spaceInviteCardKind(invite.kind)}</span>
      </div>
      <HubButton
        type="button"
        variant="secondary"
        size="compact"
        className="message-space-invite-join"
        onClick={() => openScopedSpaceJoin(accountId, invite.link, navigate)}
      >
        {messages.scopedSpaces.join}
      </HubButton>
    </div>
  );
}
