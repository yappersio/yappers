import { RotateCcw } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";

import { windowAttention } from "../../../app/notifications/windowAttention";
import type { ContactSnapshot } from "../../../bridge/backend";
import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import { scopedChannelMessagesAround } from "../../../bridge/scopedMessagesBridge";
import type { ScopedRoleSummary } from "../../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../../bridge/scopedSpacesBridge";
import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { scopedMarkThreadRead } from "../../../bridge/scopedThreadsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../../shared/ui/primitive/HubSkeleton";
import { useReadingObscured } from "../../../shared/ui/overlay/useReadingObscured";
import { useSpaceReplyJump } from "../../messageBody/replyJump";
import { useDelayed } from "../ScopedChannelView";
import { ScopedChannelTimeline } from "../ScopedChannelTimeline";
import { ScopedComposer } from "../ScopedComposer";
import { scopedAuthor, scopedExcerpt, scopedLastEditable, scopedMemberNames } from "../scopedTimelineAdapter";

import { recordInboxThreadRead } from "../../../app/notifications/inboxStore";
import { useSendFollow } from "../../composer/useSendFollow";
import { visiblePendingRows } from "../../../state/sendQueue";
import {
  pendingScopedMessage,
  scopedSendKey,
  scopedSendQueue,
  useScopedPendingRows,
  useScopedSendAliases,
  useScopedSendStatus,
} from "../scopedSendQueue";

import { threadClosedReason, threadScopeId, type ThreadAbilities } from "./threadModel";
import { useThreadMessages } from "./useScopedThreadData";

/** Pending rows belong at the newest end, which a window short of it does not show. */
const NO_PENDING: readonly ScopedMessage[] = [];

export interface ScopedThreadChatProps {
  accountId: string;
  spaceId: string;
  channel: ScopedChannelSummary;
  /** The Space's channels the reader can see (the "#" picker and channel chips). */
  channels: readonly ScopedChannelSummary[];
  thread: ScopedThreadSummary;
  abilities: ThreadAbilities;
  localName: string | null;
  contacts: readonly ContactSnapshot[];
  ownerAccountId: string | null;
  members: readonly ScopedSpaceMember[] | null;
  roles: readonly ScopedRoleSummary[] | null;
  canDeleteOthers: boolean;
  canReact: boolean;
  canAttachFiles: boolean;
  canManageExpressions: boolean;
  canManageChannels: boolean;
  /** Opens a channel mentioned in a message. */
  onOpenChannel(channelId: string): void;
  /** Unarchives the thread (the archived notice's action; the creator and managers only). */
  onUnarchive: (() => void) | null;
  composerRef: RefObject<HTMLTextAreaElement | null>;
}

/**
 * A thread's conversation: its messages in the channel's own timeline (reactions, replies, edits,
 * deletes and the rest of the row's actions work as in the channel) with the message the thread
 * started from at its head, and its own composer -- `ScopedComposer` in thread mode, so every
 * send names the thread. An archived thread, a locked one and a reader who may not write show a
 * short notice in place of the composer (an archived thread's carries Unarchive for its creator
 * and managers). The thread is marked read only while its newest end is on screen and the window
 * is attended: replies that arrive below a reader who scrolled up stay unread, also when the
 * window is focused again.
 */
export function ScopedThreadChat({
  accountId,
  spaceId,
  channel,
  channels,
  thread,
  abilities,
  localName,
  contacts,
  ownerAccountId,
  members,
  roles,
  canDeleteOthers,
  canReact,
  canAttachFiles,
  canManageExpressions,
  canManageChannels,
  onOpenChannel,
  onUnarchive,
  composerRef,
}: ScopedThreadChatProps) {
  const { messages: catalog } = useI18n();
  const text = catalog.threads;
  const spacesText = catalog.scopedSpaces;
  const channelId = channel.channelId;
  const anchor = thread.anchor;
  const view = useThreadMessages(spaceId, channelId, anchor);
  const readingObscured = useReadingObscured();

  // The thread's own sends the backend has not confirmed yet, until its page holds them.
  const scopeId = threadScopeId(channelId, anchor);
  const pendingRows = useScopedPendingRows(spaceId, scopeId);
  const { followRequest } = useSendFollow(scopedSendQueue, scopedSendKey(spaceId, scopeId));
  const sendStatus = useScopedSendStatus();
  const sendAliases = useScopedSendAliases();
  const pageIds = useMemo(() => new Set(view.messages.map((message) => message.messageId)), [view.messages]);
  const shownRows = visiblePendingRows(pendingRows, sendStatus, pageIds);
  const shownKey = shownRows.map((row) => row.localId).join(" ");
  const pending = useMemo(
    () => shownRows.map((row) => pendingScopedMessage(row, accountId)),
    // `shownRows` follows `shownKey`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [accountId, shownKey],
  );
  useEffect(() => {
    scopedSendQueue.settle(scopedSendKey(spaceId, scopeId), pageIds);
  }, [pageIds, scopeId, spaceId]);
  const [editingId, setEditingId] = useState<string | null>(null);
  const skeleton = useDelayed(view.status === "loading", 150);

  // The thread is read once its newest end is shown and again when a newer message arrives there.
  const newest = view.hasNewer ? null : (view.messages[0]?.createOperationId ?? null);
  const newestAt = view.messages[0]?.createdAtMs ?? 0;
  const marked = useRef<string | null>(null);
  const atNewest = useRef(false);
  const markRead = useCallback(() => {
    if (!atNewest.current || newest === null || marked.current === newest || readingObscured ||
      !windowAttention.attended()) return;
    marked.current = newest;
    void scopedMarkThreadRead(spaceId, channelId, anchor).then(
      // A mention of the reader in this thread is read with it.
      () => recordInboxThreadRead(accountId, spaceId, anchor, newestAt),
      () => {
        if (marked.current === newest) marked.current = null;
      },
    );
  }, [accountId, anchor, channelId, newest, newestAt, readingObscured, spaceId]);
  useEffect(() => {
    markRead();
    return windowAttention.onAttended(markRead);
  }, [markRead]);
  const { noteReader, keepRows } = view;
  const readerRow = useCallback((messageId: string | null) => {
    atNewest.current = messageId === null;
    noteReader(messageId);
    if (atNewest.current) markRead();
  }, [markRead, noteReader]);
  useEffect(() => keepRows(editingId === null ? [] : [editingId]), [editingId, keepRows]);

  const editing = editingId === null ? null : (view.messages.find((message) => message.messageId === editingId) ?? null);
  // The edited message left the thread: the edit ends.
  useEffect(() => {
    if (editingId !== null && editing === null && view.status === "ready") setEditingId(null);
  }, [editing, editingId, view.status]);
  const messagesRef = useRef(view.messages);
  messagesRef.current = view.messages;
  const edit = useCallback((message: ScopedMessage) => setEditingId(message.messageId), []);
  const editLast = useCallback(() => {
    const last = scopedLastEditable(messagesRef.current, accountId);
    if (last !== null) setEditingId(last.messageId);
  }, [accountId]);
  const endEdit = useCallback(() => setEditingId(null), []);
  const noop = useCallback(() => undefined, []);

  const closed = threadClosedReason(thread, abilities);
  const naming = useMemo(
    () => ({
      localAccountId: accountId,
      localName,
      youLabel: spacesText.authorYou,
      contacts,
      memberNames: scopedMemberNames(members ?? []),
    }),
    [accountId, contacts, localName, members, spacesText.authorYou],
  );
  // A forum post or standalone thread opens with its own first message (the post body, with its
  // attachments and reactions): it is the oldest row below, marked as the post by this label.
  const head = thread.standalone ? (
    <p data-type="caption" {...anatomyProps("p", { "data-scope": "space-thread", "data-part": "post-label" })}>
      {text.threadPostLabel}
    </p>
  ) : (
    <ThreadAnchorHead spaceId={spaceId} channelId={channelId} anchor={anchor} naming={naming} />
  );

  let body: ReactNode;
  if (view.status === "loading") {
    body = skeleton ? (
      <HubSkeletonGroup label={text.threadLoading}>
        {Array.from({ length: 4 }, (_, index) => (
          <span key={index} {...anatomyProps("span", { "data-scope": "space-thread", "data-part": "skeleton-row" })}>
            <HubSkeleton width="short" />
            <HubSkeleton width={index % 2 === 0 ? "long" : "medium"} />
          </span>
        ))}
      </HubSkeletonGroup>
    ) : null;
  } else if (view.status === "error") {
    body = (
      <HubEmptyState
        kind="error"
        size="panel"
        title={text.threadErrorTitle}
        description={spacesText.errorMessage(view.errorCode)}
        actions={
          <HubButton variant="secondary" size="sm" icon={<RotateCcw aria-hidden="true" size={16} />} onClick={view.reload}>
            {text.threadsRetry}
          </HubButton>
        }
      />
    );
  } else {
    body = (
      <ScopedChannelTimeline
        spaceId={spaceId}
        channelId={channelId}
        channelName={thread.title}
        channels={channels}
        onOpenChannel={onOpenChannel}
        localAccountId={accountId}
        localName={localName}
        contacts={contacts}
        ownerAccountId={ownerAccountId}
        members={members}
        roles={roles}
        canDeleteOthers={canDeleteOthers}
        canPin={false}
        canReact={canReact}
        messages={view.messages}
        pending={view.hasNewer ? NO_PENDING : pending}
        followRequest={followRequest}
        rowKeys={sendAliases}
        hasOlder={view.hasOlder}
        olderStatus={view.olderStatus}
        onLoadOlder={view.loadOlder}
        hasNewer={view.hasNewer}
        newerStatus={view.newerStatus}
        onLoadNewer={view.loadNewer}
        onJumpToNewest={view.showNewest}
        onReaderRow={readerRow}
        onReachNewest={markRead}
        head={head}
        newDividerId={null}
        dividerRead={false}
        editingId={editingId}
        onEdit={edit}
        highlightId={null}
        onHighlightEnd={noop}
        threadAnchor={anchor}
      />
    );
  }

  return (
    <div
      data-chat-surface=""
      data-phase={view.status}
      {...anatomyProps("div", { "data-scope": "space-channel", "data-part": "root" })}
    >
      <div {...anatomyProps("div", { "data-scope": "space-channel", "data-part": "messages" })}>
        {body}
        {view.status === "ready" && view.messages.length === 0 && !thread.standalone && (
          <p data-type="caption" {...anatomyProps("p", { "data-scope": "space-thread", "data-part": "empty" })}>
            {text.threadEmpty}
          </p>
        )}
      </div>
      {closed === null ? (
        <ScopedComposer
          accountId={accountId}
          spaceId={spaceId}
          channelId={channelId}
          channelName={thread.title}
          channels={channels}
          thread={anchor}
          placeholder={text.threadComposerPlaceholder(thread.title)}
          readOnly={false}
          canAttach={canAttachFiles}
          canPoll={false}
          canManageExpressions={canManageExpressions}
          canManageChannels={canManageChannels}
          members={members}
          contacts={contacts}
          localName={localName}
          editing={editing}
          onEditLast={editLast}
          onEditEnd={endEdit}
          inputRef={composerRef}
        />
      ) : (
        <div role="status" {...anatomyProps("div", { "data-scope": "space-thread", "data-part": "closed" })}>
          <span data-type="caption">
            {closed === "archived"
              ? text.threadArchivedNotice
              : closed === "locked"
                ? text.threadLockedNotice
                : text.threadNoReplyAccess}
          </span>
          {closed === "archived" && onUnarchive !== null && (
            <HubButton variant="secondary" size="sm" onClick={onUnarchive}>
              {text.threadUnarchive}
            </HubButton>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * The message a thread started from, at the head of its panel: who wrote it and the start of its
 * text. It is read from the channel (the one-message page the reply jump reads) and shown only
 * once found; a click brings it into view in the channel.
 */
function ThreadAnchorHead({
  spaceId,
  channelId,
  anchor,
  naming,
}: {
  spaceId: string;
  channelId: string;
  anchor: string;
  naming: Parameters<typeof scopedAuthor>[1];
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const jump = useSpaceReplyJump();
  const [message, setMessage] = useState<ScopedMessage | null>(null);
  useEffect(() => {
    let live = true;
    setMessage(null);
    void scopedChannelMessagesAround(spaceId, channelId, anchor, 2).then(
      (page) => {
        if (live) setMessage(page.messages.find((candidate) => candidate.createOperationId === anchor) ?? null);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [anchor, channelId, spaceId]);
  if (message === null) return null;
  const excerpt = scopedExcerpt(message);
  return (
    <button
      type="button"
      data-actionable={jump === null ? undefined : ""}
      {...anatomyProps("button", { "data-scope": "space-thread", "data-part": "anchor" })}
      onClick={() => {
        if (jump !== null) void jump(anchor);
      }}
    >
      <span data-type="caption" {...anatomyProps("span", { "data-scope": "space-thread", "data-part": "anchor-label" })}>
        {text.threadStartedFrom}
      </span>
      <span data-user-text="" {...anatomyProps("span", { "data-scope": "space-thread", "data-part": "anchor-author" })}>
        {scopedAuthor(message.authorAccountId, naming).name}
      </span>
      {excerpt.length > 0 && (
        <span data-user-text="" {...anatomyProps("span", { "data-scope": "space-thread", "data-part": "anchor-text" })}>
          {excerpt}
        </span>
      )}
    </button>
  );
}
