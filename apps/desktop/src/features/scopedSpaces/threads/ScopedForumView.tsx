import { MessageSquareText, Plus, RotateCcw } from "lucide-react";
import { useMemo, useState } from "react";

import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import type { ScopedForumTag } from "../../../bridge/scopedThreadsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubSegmented } from "../../../shared/ui/primitive/HubSegmented";
import { HubSkeleton, HubSkeletonGroup } from "../../../shared/ui/primitive/HubSkeleton";
import { useDelayed } from "../ScopedChannelView";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedTimelineAdapter";
import { ScopedUnreadCount } from "../ScopedUnreadCount";

import { ScopedForumThumb } from "./ScopedForumThumb";
import { ScopedNewThreadDialog } from "./ScopedNewThreadDialog";
import { agoLabel, useThreadActions, type ThreadsText } from "./ThreadActionsContext";
import { forumListView, type ForumSort } from "./threadModel";
import { useChannelThreads, useForumTags } from "./useScopedThreadData";

/**
 * A forum channel's main view (docs/design/threads.md): the list of its posts instead of a
 * timeline. A post is a standalone thread; its row shows the title, its tags, who started it, how
 * many replies it has and when it was last active. The list sorts by latest activity or by
 * creation, and filters by one tag at a time. "New post" (a holder of `create_threads`) opens the
 * post dialog; a click on a row opens the post's thread beside the list.
 */
export function ScopedForumView({
  spaceId,
  channel,
  naming,
  canCreate,
}: {
  spaceId: string;
  channel: ScopedChannelSummary;
  naming: ScopedAuthorNaming;
  canCreate: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const spacesText = messages.scopedSpaces;
  const actions = useThreadActions();
  const channelId = channel.channelId;
  const threads = useChannelThreads(spaceId, channelId);
  const tags = useForumTags(spaceId, channelId);
  const [sort, setSort] = useState<ForumSort>("activity");
  const [tagId, setTagId] = useState<number | null>(null);
  const [posting, setPosting] = useState(false);
  const skeleton = useDelayed(threads.state.status === "loading", 150);
  const data = threads.state.status === "loading" ? null : threads.state.data;
  const forumTags = tags.state.status === "loading" ? null : tags.state.data;
  const tagList = forumTags?.tags ?? [];
  const posts = useMemo(() => forumListView(data ?? [], sort, tagId), [data, sort, tagId]);
  const byId = useMemo(() => new Map(tagList.map((tag) => [tag.id, tag])), [tagList]);
  // A tag the forum no longer has cannot be filtered by.
  const activeTag = tagId !== null && byId.has(tagId) ? tagId : null;

  return (
    <section
      aria-label={text.forumPostsLabel(channel.name)}
      data-chat-surface=""
      {...anatomyProps("section", { "data-scope": "space-forum", "data-part": "root" })}
    >
      <div {...anatomyProps("div", { "data-scope": "space-forum", "data-part": "toolbar" })}>
        <HubSegmented
          label={text.forumSortLabel}
          value={sort}
          onValueChange={(value) => setSort(value === "created" ? "created" : "activity")}
          options={[
            { value: "activity", label: text.forumSortActivity },
            { value: "created", label: text.forumSortCreated },
          ]}
        />
        {canCreate && (
          <HubButton variant="primary" size="sm" icon={<Plus aria-hidden="true" size={16} />} onClick={() => setPosting(true)}>
            {text.forumNewPost}
          </HubButton>
        )}
      </div>
      {tagList.length > 0 && (
        <div
          role="group"
          aria-label={text.forumTagFilterLabel}
          {...anatomyProps("div", { "data-scope": "space-forum", "data-part": "filters" })}
        >
          <TagChip pressed={activeTag === null} onClick={() => setTagId(null)} label={text.forumAllTags} />
          {tagList.map((tag) => (
            <TagChip
              key={tag.id}
              pressed={activeTag === tag.id}
              onClick={() => setTagId(activeTag === tag.id ? null : tag.id)}
              label={tag.name}
              emoji={tag.emoji}
              userText
            />
          ))}
        </div>
      )}
      <div
        aria-busy={threads.state.status === "loading" || undefined}
        {...anatomyProps("div", { "data-scope": "space-forum", "data-part": "body" })}
      >
        {threads.state.status === "loading" && skeleton && (
          <HubSkeletonGroup label={text.forumLoading}>
            {Array.from({ length: 5 }, (_, index) => (
              <span key={index} {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "skeleton-row" })}>
                <HubSkeleton width="medium" />
                <HubSkeleton width="long" />
              </span>
            ))}
          </HubSkeletonGroup>
        )}
        {threads.state.status === "error" && data === null && (
          <HubEmptyState
            kind="error"
            size="panel"
            title={text.forumErrorTitle}
            description={spacesText.errorMessage(threads.state.errorCode)}
            actions={
              <HubButton variant="secondary" size="sm" icon={<RotateCcw aria-hidden="true" size={16} />} onClick={threads.reload}>
                {text.threadsRetry}
              </HubButton>
            }
          />
        )}
        {data !== null && posts.length === 0 && (
          <HubEmptyState
            kind="no-results"
            size="panel"
            description={activeTag === null ? text.forumEmpty : text.forumNoMatch}
            actions={
              activeTag === null && canCreate ? (
                <HubButton variant="primary" size="sm" onClick={() => setPosting(true)}>
                  {text.forumNewPost}
                </HubButton>
              ) : undefined
            }
          />
        )}
        {posts.length > 0 && (
          <ul aria-label={text.forumPostsLabel(channel.name)} {...anatomyProps("ul", { "data-scope": "space-forum", "data-part": "list" })}>
            {posts.map((post) => (
              <PostRow
                key={post.anchor}
                spaceId={spaceId}
                post={post}
                text={text}
                naming={naming}
                tags={post.tags.map((id) => byId.get(id)).filter((tag): tag is ScopedForumTag => tag !== undefined)}
                unreadLabel={spacesText.unreadCount}
                onOpen={() => actions?.openThread({ channelId, anchor: post.anchor, summary: post })}
              />
            ))}
          </ul>
        )}
      </div>
      <ScopedNewThreadDialog
        open={posting}
        mode="post"
        spaceId={spaceId}
        channelId={channelId}
        forumTags={forumTags}
        onClose={() => setPosting(false)}
        onStarted={(started) => {
          threads.reload();
          actions?.openThread({ channelId, anchor: started.anchor, created: true });
        }}
      />
    </section>
  );
}

function TagChip({
  label,
  emoji = null,
  pressed,
  userText = false,
  onClick,
}: {
  label: string;
  emoji?: string | null;
  pressed: boolean;
  userText?: boolean;
  onClick(): void;
}) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      {...anatomyProps("button", { "data-scope": "space-forum-tag", "data-part": "chip" })}
      onClick={onClick}
    >
      {emoji !== null && <span aria-hidden="true">{emoji}</span>}
      <span data-user-text={userText ? "" : undefined}>{label}</span>
    </button>
  );
}

function PostRow({
  spaceId,
  post,
  text,
  naming,
  tags,
  unreadLabel,
  onOpen,
}: {
  spaceId: string;
  post: ScopedThreadSummary;
  text: ThreadsText;
  naming: ScopedAuthorNaming;
  tags: readonly ScopedForumTag[];
  unreadLabel(display: string): string;
  onOpen(): void;
}) {
  return (
    <li
      data-hidden={post.hidden ? "" : undefined}
      data-archived={post.archived ? "" : undefined}
      data-unread={post.unread > 0 ? "" : undefined}
      {...anatomyProps("li", { "data-scope": "space-forum", "data-part": "post" })}
    >
      <button
        type="button"
        aria-label={text.forumPostLabel(post.title)}
        {...anatomyProps("button", { "data-scope": "space-forum", "data-part": "post-open" })}
        onClick={onOpen}
      >
        <span {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "post-title-line" })}>
          <span
            data-user-text=""
            data-truncate=""
            {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "post-title" })}
          >
            {post.title}
          </span>
          {post.unread > 0 && <ScopedUnreadCount count={post.unread} describe={unreadLabel} />}
        </span>
        {tags.length > 0 && (
          <span {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "post-tags" })}>
            {tags.map((tag) => (
              <span key={tag.id} data-type="badge" {...anatomyProps("span", { "data-scope": "space-forum-tag", "data-part": "badge" })}>
                {tag.emoji !== null && <span aria-hidden="true">{tag.emoji}</span>}
                <span data-user-text="">{tag.name}</span>
              </span>
            ))}
          </span>
        )}
        <span data-type="caption" {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "post-meta" })}>
          <span data-user-text="">{text.forumPostBy(scopedAuthor(post.creatorAccountId, naming).name)}</span>
          {text.threadSeparator}
          <MessageSquareText aria-hidden="true" size={12} {...anatomyProps("svg", { "data-scope": "space-forum", "data-part": "post-icon" })} />
          {` ${text.threadReplies(post.replyCount)}${text.threadSeparator}${text.forumLastActivity(agoLabel(text, post.lastActivityMs))}`}
        </span>
        <ScopedForumThumb spaceId={spaceId} channelId={post.channelId} anchor={post.anchor} />
      </button>
    </li>
  );
}
