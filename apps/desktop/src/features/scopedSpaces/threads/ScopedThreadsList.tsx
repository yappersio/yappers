import { Lock, Plus, RotateCcw } from "lucide-react";
import { useMemo, useState } from "react";

import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { scopedUpdateThread } from "../../../bridge/scopedThreadsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { CloseIcon } from "../../../shared/ui/icons/HubIcons";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubSegmented } from "../../../shared/ui/primitive/HubSegmented";
import { HubSkeleton, HubSkeletonGroup } from "../../../shared/ui/primitive/HubSkeleton";
import { useDelayed } from "../ScopedChannelView";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedTimelineAdapter";
import { ScopedUnreadCount } from "../ScopedUnreadCount";

import { agoLabel, type ThreadsText } from "./ThreadActionsContext";
import { splitThreads } from "./threadModel";
import { useChannelThreads } from "./useScopedThreadData";

export type Tab = "active" | "archived";

/**
 * A channel's Threads list, in the side column (docs/design/threads.md): Active and Archived tabs,
 * latest activity first, each row the thread's title with its unread count, how many replies it
 * has and when the last one came. A thread the reader hid for itself is not listed. A thread a
 * moderator hid is listed for managers only, dimmed, with Unhide. "New thread" (for a holder of
 * `create_threads`) starts one that is not tied to a message.
 */
export function ScopedThreadsList({
  spaceId,
  channelId,
  channelName,
  naming,
  canCreate,
  initialTab = "active",
  onNewThread,
  onOpen,
  onClose,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  naming: ScopedAuthorNaming;
  canCreate: boolean;
  /** The tab the list opens on (the Active tab unless told otherwise). */
  initialTab?: Tab;
  onNewThread(): void;
  onOpen(thread: ScopedThreadSummary): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const spacesText = messages.scopedSpaces;
  const { state, reload } = useChannelThreads(spaceId, channelId);
  const [tab, setTab] = useState<Tab>(initialTab);
  const skeleton = useDelayed(state.status === "loading", 150);
  const data = state.status === "ready" ? state.data : state.status === "error" ? state.data : null;
  const tabs = useMemo(() => splitThreads(data ?? []), [data]);
  const shown = tabs[tab];

  async function unhide(thread: ScopedThreadSummary) {
    try {
      await scopedUpdateThread(spaceId, channelId, thread.threadId, { hidden: false });
      reload();
    } catch (error) {
      toast.show({
        tone: "danger",
        title: text.threadActionFailed,
        description: spacesText.errorMessage(commandErrorCode(error)),
      });
    }
  }

  return (
    <section
      aria-label={text.threadsListLabel(channelName)}
      {...anatomyProps("section", { "data-scope": "space-threads", "data-part": "root" })}
    >
      <header {...anatomyProps("header", { "data-scope": "space-threads", "data-part": "header" })}>
        <h2
          data-type="panel-title"
          {...anatomyProps("h2", { "data-scope": "space-threads", "data-part": "title" })}
        >
          {text.threadsTitle}
        </h2>
        {canCreate && (
          <HubButton variant="secondary" size="sm" icon={<Plus aria-hidden="true" size={16} />} onClick={onNewThread}>
            {text.newThread}
          </HubButton>
        )}
        <HubIconButton label={text.threadsClose} size="sm" icon={<CloseIcon aria-hidden="true" />} onClick={onClose} />
      </header>
      <div {...anatomyProps("div", { "data-scope": "space-threads", "data-part": "tabs" })}>
        <HubSegmented
          label={text.threadsTabsLabel}
          value={tab}
          onValueChange={(value) => setTab(value === "archived" ? "archived" : "active")}
          options={[
            { value: "active", label: text.threadsTabActive },
            { value: "archived", label: text.threadsTabArchived },
          ]}
        />
      </div>
      <div
        aria-busy={state.status === "loading" || undefined}
        {...anatomyProps("div", { "data-scope": "space-threads", "data-part": "body" })}
      >
        {state.status === "loading" && skeleton && (
          <HubSkeletonGroup label={text.threadsLoading}>
            {Array.from({ length: 4 }, (_, index) => (
              <span key={index} {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "skeleton-row" })}>
                <HubSkeleton width="short" />
                <HubSkeleton width="long" />
              </span>
            ))}
          </HubSkeletonGroup>
        )}
        {state.status === "error" && data === null && (
          <HubEmptyState
            kind="error"
            size="panel"
            title={text.threadsErrorTitle}
            description={spacesText.errorMessage(state.errorCode)}
            actions={
              <HubButton variant="secondary" size="sm" icon={<RotateCcw aria-hidden="true" size={16} />} onClick={reload}>
                {text.threadsRetry}
              </HubButton>
            }
          />
        )}
        {data !== null && shown.length === 0 && (
          <HubEmptyState
            kind="no-results"
            size="panel"
            description={tab === "active" ? text.threadsEmptyActive : text.threadsEmptyArchived}
          />
        )}
        {shown.length > 0 && (
          <ul
            aria-label={text.threadsListLabel(channelName)}
            {...anatomyProps("ul", { "data-scope": "space-threads", "data-part": "list" })}
          >
            {shown.map((thread) => (
              <ThreadRow
                key={thread.anchor}
                thread={thread}
                text={text}
                naming={naming}
                unreadLabel={spacesText.unreadCount}
                onOpen={() => onOpen(thread)}
                onUnhide={thread.hidden && thread.canManage ? () => void unhide(thread) : null}
              />
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}

function ThreadRow({
  thread,
  text,
  naming,
  unreadLabel,
  onOpen,
  onUnhide,
}: {
  thread: ScopedThreadSummary;
  text: ThreadsText;
  naming: ScopedAuthorNaming;
  unreadLabel(display: string): string;
  onOpen(): void;
  onUnhide: (() => void) | null;
}) {
  const last = thread.lastMessage;
  const meta = last === null || thread.replyCount === 0
    ? text.threadNoReplies
    : text.threadLastReply(thread.replyCount, agoLabel(text, last.createdAtMs));
  return (
    <li
      data-hidden={thread.hidden ? "" : undefined}
      data-archived={thread.archived ? "" : undefined}
      data-unread={thread.unread > 0 ? "" : undefined}
      {...anatomyProps("li", { "data-scope": "space-threads", "data-part": "row" })}
    >
      <button
        type="button"
        aria-label={text.threadSummaryLabel(thread.title)}
        {...anatomyProps("button", { "data-scope": "space-threads", "data-part": "open" })}
        onClick={onOpen}
      >
        <span {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "row-title-line" })}>
          <span
            data-user-text=""
            data-truncate=""
            {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "row-title" })}
          >
            {thread.title}
          </span>
          {thread.locked && (
            <Lock
              size={12}
              aria-label={text.threadBadgeLocked}
              {...anatomyProps("svg", { "data-scope": "space-threads", "data-part": "row-lock" })}
            />
          )}
          {thread.hidden && (
            <span data-type="badge" {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "row-badge" })}>
              {text.threadBadgeHidden}
            </span>
          )}
          {thread.unread > 0 && <ScopedUnreadCount count={thread.unread} describe={unreadLabel} />}
        </span>
        {last !== null && (
          <span data-truncate="" {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "row-last" })}>
            <span data-user-text="">{scopedAuthor(last.authorAccountId, naming).name}</span>
            {": "}
            <span data-user-text="">{last.preview ?? text.threadMediaPreview}</span>
          </span>
        )}
        <span data-type="caption" {...anatomyProps("span", { "data-scope": "space-threads", "data-part": "row-meta" })}>
          {meta}
        </span>
      </button>
      {onUnhide !== null && (
        <HubButton variant="secondary" size="xs" onClick={onUnhide}>
          {text.threadUnhideAction}
        </HubButton>
      )}
    </li>
  );
}
