import { MessagesSquare } from "lucide-react";
import { memo } from "react";

import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedTimelineAdapter";

import { agoLabel, useThreadActions } from "./ThreadActionsContext";

/**
 * The compact box under an anchor message that has a thread: the thread's title, then its last
 * message (who and a one-line preview), then "N replies - last reply 2m". A click opens the
 * thread. Only an anchor with a thread draws it; an ordinary message gets no row.
 */
export const ScopedThreadSummaryBox = memo(function ScopedThreadSummaryBox({
  thread,
  naming,
}: {
  thread: ScopedThreadSummary;
  naming: ScopedAuthorNaming;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const actions = useThreadActions();
  if (actions === null) return null;
  const last = thread.lastMessage;
  const preview = last === null ? null : (last.preview ?? text.threadMediaPreview);
  const meta = thread.replyCount === 0 || last === null
    ? text.threadNoReplies
    : text.threadLastReply(thread.replyCount, agoLabel(text, last.createdAtMs));
  return (
    <button
      type="button"
      {...anatomyProps("button", { "data-scope": "space-thread-summary", "data-part": "root" })}
      data-unread={thread.unread > 0 ? "" : undefined}
      aria-label={text.threadSummaryLabel(thread.title)}
      onClick={() => actions.openThread({ channelId: thread.channelId, anchor: thread.anchor, summary: thread })}
    >
      <MessagesSquare
        aria-hidden="true"
        size={16}
        {...anatomyProps("svg", { "data-scope": "space-thread-summary", "data-part": "icon" })}
      />
      <span {...anatomyProps("span", { "data-scope": "space-thread-summary", "data-part": "body" })}>
        <span
          data-user-text=""
          data-truncate=""
          {...anatomyProps("span", { "data-scope": "space-thread-summary", "data-part": "title" })}
        >
          {thread.title}
        </span>
        {last !== null && preview !== null && (
          <span
            data-truncate=""
            {...anatomyProps("span", { "data-scope": "space-thread-summary", "data-part": "last" })}
          >
            <span data-user-text="">{scopedAuthor(last.authorAccountId, naming).name}</span>
            {": "}
            <span data-user-text="">{preview}</span>
          </span>
        )}
        <span
          data-type="caption"
          {...anatomyProps("span", { "data-scope": "space-thread-summary", "data-part": "meta" })}
        >
          {meta}
        </span>
      </span>
      {thread.unread > 0 && (
        <span
          role="img"
          aria-label={text.threadUnread(thread.unread)}
          {...anatomyProps("span", { "data-scope": "space-thread-summary", "data-part": "dot" })}
        />
      )}
    </button>
  );
});

/**
 * The one small system line that stands for a standalone thread's first message in the channel's
 * timeline: "<author> started a thread: <title> - See all threads". The title opens the thread, the
 * link the channel's Threads list.
 */
export const ScopedThreadStartedLine = memo(function ScopedThreadStartedLine({
  thread,
  authorAccountId,
  naming,
}: {
  thread: ScopedThreadSummary;
  authorAccountId: string;
  naming: ScopedAuthorNaming;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const actions = useThreadActions();
  if (actions === null) return null;
  return (
    <p
      data-type="caption"
      {...anatomyProps("p", { "data-scope": "space-thread-line", "data-part": "root" })}
    >
      <MessagesSquare
        aria-hidden="true"
        size={14}
        {...anatomyProps("svg", { "data-scope": "space-thread-line", "data-part": "icon" })}
      />
      <span data-user-text="">{scopedAuthor(authorAccountId, naming).name}</span>
      {` ${text.threadStarted}: `}
      <button
        type="button"
        data-user-text=""
        aria-label={text.threadSummaryLabel(thread.title)}
        {...anatomyProps("button", { "data-scope": "space-thread-line", "data-part": "title" })}
        onClick={() => actions.openThread({ channelId: thread.channelId, anchor: thread.anchor, summary: thread })}
      >
        {thread.title}
      </button>
      {text.threadSeparator}
      <button
        type="button"
        {...anatomyProps("button", { "data-scope": "space-thread-line", "data-part": "all" })}
        onClick={() => actions.openThreadList(thread.channelId)}
      >
        {text.threadSeeAll}
      </button>
    </p>
  );
});
