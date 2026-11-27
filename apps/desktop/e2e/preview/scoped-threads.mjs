// Threads and forum channels for the scoped preview backend (docs/design/threads.md):
// `scoped_channel_threads`, `scoped_sidebar_threads`, `scoped_thread_messages`,
// `scoped_create_thread`, `scoped_start_thread`, `scoped_update_thread`, `scoped_forum_tags`,
// `scoped_set_forum_tags`, `scoped_set_thread_following`, `scoped_set_thread_hidden_for_me` and
// `scoped_mark_thread_read`, over a small in-memory store on each channel: `channel.threads`
// (the settings records) and `channel.threadMessages` (the replies, oldest first). A standalone
// thread's first message lives in `channel.messages` like the backend's main timeline keeps it,
// with `threadId` set to its own id; every other thread message stays out of the main timeline.

import { hexCursor, hexId, parseHexCursor } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";
import { channelModeFor, permissionsOf } from "./scoped-state.mjs";

const MAX_PAGE_LIMIT = 200;
const MAX_TITLE_CHARS = 100;
const MAX_POST_TAGS = 5;
const MAX_FORUM_TAGS = 20;
const MAX_TAG_NAME_CHARS = 20;
/** The sidebar lists this many threads under a channel, then "N more". */
const SIDEBAR_ROWS = 5;
const MAX_UNREAD = 100;
const AUTO_ARCHIVES = ["1h", "24h", "3d", "1w"];

function chars(text) {
  return [...text].length;
}

/** `{ threads, decorate, commands }` for `messageHandlers`; `append` adds a message (see there). */
export function threadHandlers(context, { append }) {
  function threadsOf(channel) {
    channel.threads ??= [];
    return channel.threads;
  }
  function repliesOf(channel, anchor) {
    return (channel.threadMessages ?? []).filter((message) => message.threadId === anchor);
  }

  /** A text or forum channel the local account reads. */
  function readable(args) {
    const space = context.memberSpace(args.spaceId);
    const channel = context.channel(space, args.channelId);
    if (channelModeFor(space, channel, context.localAccountId()) === null) refuse("scoped_no_channel_access");
    if (channel.channelType !== "text" && channel.channelType !== "forum") refuse("scoped_rejected");
    return { space, channel };
  }

  function canManage(space) {
    return permissionsOf(space, context.localAccountId()).includes("manage_threads");
  }

  function summary(space, channel, thread) {
    const replies = repliesOf(channel, thread.anchor).filter((message) => message.content.kind === "available");
    const last = replies.at(-1) ?? null;
    const me = context.localAccountId();
    const unread = replies.filter(
      (message) => message.authorAccountId !== me && message.createdAtMs > thread.readAtMs,
    ).length;
    return {
      threadId: thread.threadId,
      anchor: thread.anchor,
      channelId: channel.channelId,
      creatorAccountId: thread.creatorAccountId,
      createdAtMs: thread.createdAtMs,
      title: thread.title,
      archived: thread.archived,
      locked: thread.locked,
      hidden: thread.hidden,
      hiddenForMe: thread.hiddenForMe,
      following: thread.following,
      autoArchive: thread.autoArchive,
      tags: [...thread.tags],
      standalone: thread.standalone,
      replyCount: replies.length,
      lastActivityMs: last?.createdAtMs ?? thread.createdAtMs,
      lastMessage:
        last === null
          ? null
          : {
              createOperationId: last.createOperationId,
              authorAccountId: last.authorAccountId,
              createdAtMs: last.createdAtMs,
              preview: last.content.text ? [...last.content.text.split("\n")[0]].slice(0, 120).join("") : null,
            },
      unread: Math.min(unread, MAX_UNREAD),
      readAtMs: thread.readAtMs ?? null,
      canManage: canManage(space),
    };
  }

  /** The thread a message anchors or starts, as the main timeline shows it. */
  function decorate(space, channel, message) {
    const thread = (channel.threads ?? []).find((candidate) => candidate.anchor === message.createOperationId);
    if (thread === undefined || (thread.hidden && !canManage(space))) return message;
    return { ...message, thread: summary(space, channel, thread) };
  }

  function findByAnchor(channel, anchor) {
    const thread = threadsOf(channel).find((candidate) => candidate.anchor === anchor);
    if (thread === undefined) refuse("scoped_not_found");
    return thread;
  }

  function validTitle(title) {
    if (typeof title !== "string" || title.trim().length === 0 || chars(title) > MAX_TITLE_CHARS) {
      refuse("scoped_invalid_input");
    }
  }

  function validTags(channel, tags) {
    if (!Array.isArray(tags) || tags.length > MAX_POST_TAGS) refuse("scoped_invalid_input");
    if (tags.some((tag) => !Number.isInteger(tag) || tag < 0 || tag > 65_535)) refuse("scoped_invalid_input");
  }

  function forumTagsOf(channel) {
    channel.forumTags ??= { tags: [], requireTag: false };
    return channel.forumTags;
  }

  function newThread(space, channel, fields) {
    const thread = {
      threadId: context.nextId("thread"),
      creatorAccountId: context.localAccountId(),
      createdAtMs: Date.now(),
      archived: false,
      locked: false,
      hidden: false,
      hiddenForMe: false,
      following: true,
      autoArchive: "24h",
      tags: [],
      standalone: false,
      readAtMs: Date.now() - 1,
      ...fields,
    };
    threadsOf(channel).push(thread);
    context.invalidate(scope.channel(space.spaceId, channel.channelId));
    return thread;
  }

  const commands = {
    scoped_channel_threads(args) {
      const { space, channel } = readable(args);
      return threadsOf(channel)
        .filter((thread) => !thread.hidden || canManage(space))
        .map((thread) => summary(space, channel, thread))
        .sort((a, b) => b.lastActivityMs - a.lastActivityMs);
    },
    scoped_sidebar_threads(args) {
      const space = context.memberSpace(args.spaceId);
      const rows = [];
      for (const channel of space.channels) {
        if (channel.channelType !== "text" && channel.channelType !== "forum") continue;
        if (channelModeFor(space, channel, context.localAccountId()) === null) continue;
        const live = threadsOf(channel)
          .filter((thread) => !thread.archived && !thread.hidden && !thread.hiddenForMe)
          .map((thread) => summary(space, channel, thread))
          .sort((a, b) => b.lastActivityMs - a.lastActivityMs);
        if (live.length === 0) continue;
        rows.push({
          channelId: channel.channelId,
          threads: live.slice(0, SIDEBAR_ROWS),
          more: Math.max(0, live.length - SIDEBAR_ROWS),
        });
      }
      return rows;
    },
    scoped_thread_messages(args) {
      const { space, channel } = readable(args);
      const thread = findByAnchor(channel, args.anchor);
      const first = thread.standalone
        ? channel.messages.filter((message) => message.createOperationId === thread.anchor)
        : [];
      const all = [...first, ...repliesOf(channel, thread.anchor)].map((message) =>
        message.createOperationId === thread.anchor ? decorate(space, channel, message) : message,
      );
      const limit = Number.isInteger(args.limit) ? Math.min(Math.max(args.limit, 1), MAX_PAGE_LIMIT) : 50;
      let end = all.length;
      if (args.before !== null && args.before !== undefined) {
        const offset = parseHexCursor(args.before);
        if (offset === null || offset > all.length) refuse("scoped_invalid_input");
        end = offset;
      }
      const start = Math.max(0, end - limit);
      return {
        messages: all.slice(start, end).reverse(),
        nextCursor: start > 0 ? hexCursor(start) : null,
        locked: false,
      };
    },
    scoped_create_thread(args) {
      const { space, channel } = readable(args);
      context.requirePermission(space, "create_threads");
      validTitle(args.title);
      const anchor = channel.messages.find((message) => message.createOperationId === args.anchor);
      if (anchor === undefined || anchor.threadId !== undefined) refuse("scoped_not_found");
      if (threadsOf(channel).some((thread) => thread.anchor === args.anchor)) refuse("scoped_rejected");
      const thread = newThread(space, channel, { anchor: args.anchor, title: args.title.trim() });
      return { operationId: thread.threadId };
    },
    scoped_start_thread(args) {
      const { space, channel } = readable(args);
      context.requirePermission(space, "create_threads");
      validTitle(args.title);
      if (typeof args.text !== "string" || args.text.trim().length === 0) refuse("scoped_invalid_input");
      const tags = args.tags ?? [];
      validTags(channel, tags);
      const forum = forumTagsOf(channel);
      if (channel.channelType === "forum" && forum.requireTag && tags.length === 0) refuse("scoped_invalid_input");
      const sent = append(space, channel, args.text, [], null, "self");
      const thread = newThread(space, channel, {
        anchor: sent.operationId,
        title: args.title.trim(),
        tags: [...tags],
        standalone: true,
      });
      return { threadId: thread.threadId, anchor: thread.anchor };
    },
    scoped_update_thread(args) {
      const { space, channel } = readable(args);
      const thread = threadsOf(channel).find((candidate) => candidate.threadId === args.threadId);
      if (thread === undefined) refuse("scoped_not_found");
      const update = args.update ?? {};
      const manage = canManage(space);
      const owner = manage || thread.creatorAccountId === context.localAccountId();
      if ((update.locked !== undefined || update.hidden !== undefined) && !manage) refuse("scoped_rejected");
      const ownFields = ["title", "archived", "autoArchive", "tags"];
      if (ownFields.some((field) => update[field] !== undefined) && !owner) refuse("scoped_rejected");
      if (update.title !== undefined) validTitle(update.title);
      if (update.tags !== undefined) validTags(channel, update.tags);
      if (update.autoArchive !== undefined && !AUTO_ARCHIVES.includes(update.autoArchive)) {
        refuse("scoped_invalid_input");
      }
      if (update.title !== undefined) thread.title = update.title.trim();
      for (const field of ["archived", "locked", "hidden", "autoArchive"]) {
        if (update[field] !== undefined) thread[field] = update[field];
      }
      if (update.tags !== undefined) thread.tags = [...update.tags];
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("thread-update") };
    },
    scoped_forum_tags(args) {
      const { channel } = readable(args);
      const forum = forumTagsOf(channel);
      return { tags: forum.tags.map((tag) => ({ ...tag })), requireTag: forum.requireTag };
    },
    scoped_set_forum_tags(args) {
      const { space, channel } = readable(args);
      context.requirePermission(space, "manage_channels");
      const next = args.tags;
      if (!Array.isArray(next?.tags) || next.tags.length > MAX_FORUM_TAGS || typeof next.requireTag !== "boolean") {
        refuse("scoped_invalid_input");
      }
      const ids = new Set();
      for (const tag of next.tags) {
        const bad = !Number.isInteger(tag.id) || ids.has(tag.id) || typeof tag.name !== "string" ||
          tag.name.trim().length === 0 || chars(tag.name) > MAX_TAG_NAME_CHARS;
        if (bad) refuse("scoped_invalid_input");
        ids.add(tag.id);
      }
      channel.forumTags = {
        tags: next.tags.map((tag) => ({ id: tag.id, name: tag.name, emoji: tag.emoji ?? null })),
        requireTag: next.requireTag,
      };
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("forum-tags") };
    },
    scoped_set_thread_following(args) {
      const thread = findAnywhere(args.spaceId, args.anchor);
      thread.record.following = args.following === true;
      context.invalidate(scope.channel(args.spaceId, thread.channel.channelId));
      return null;
    },
    scoped_set_thread_hidden_for_me(args) {
      const thread = findAnywhere(args.spaceId, args.anchor);
      thread.record.hiddenForMe = args.hidden === true;
      context.invalidate(scope.channel(args.spaceId, thread.channel.channelId));
      return null;
    },
    scoped_mark_thread_read(args) {
      const { channel } = readable(args);
      const thread = findByAnchor(channel, args.anchor);
      // The signed time of the newest thread message read, as the backend keeps it.
      thread.readAtMs = Math.max(
        thread.readAtMs ?? 0,
        ...repliesOf(channel, thread.anchor).map((message) => message.createdAtMs),
      );
      return null;
    },
    scoped_thread_summary(args) {
      const { space, channel } = readable(args);
      const thread = threadsOf(channel).find((candidate) => candidate.anchor === args.anchor);
      return thread === undefined || (thread.hidden && !canManage(space)) ? null : summary(space, channel, thread);
    },
    // Preview only: another member writes in a thread. The reader is told as the backend tells it:
    // when it follows the thread, or the message mentions it (`args.mention`).
    preview_receive_thread_message(args) {
      const { space, channel } = readable(args);
      const thread = findByAnchor(channel, args.thread);
      const author = space.members.find((member) => member.accountId === args.authorAccountId);
      if (author === undefined || author.accountId === context.localAccountId()) refuse("scoped_not_member");
      if (typeof args.text !== "string" || args.text.trim().length === 0) refuse("scoped_invalid_input");
      (channel.threadMessages ??= []).push({
        messageId: context.nextId("message"),
        createOperationId: context.nextId("operation"),
        authorAccountId: author.accountId,
        authorDeviceId: hexId(`preview:device:${author.accountId}`),
        createdAtMs: Date.now(),
        edited: false,
        content: { kind: "available", text: args.text, attachments: [], gif: null, gifInvalid: false, sticker: null },
        delivery: null,
        reactions: [],
        pinned: false,
        blockedAuthor: false,
        newcomer: false,
        roleMention: false,
        replyTo: null,
        review: null,
        threadId: thread.anchor,
      });
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      if (thread.following || args.mention === true) {
        context.invalidate(scope.thread(space.spaceId, channel.channelId, thread.anchor, args.mention === true));
      }
      return null;
    },
  };

  /** The thread whose anchor is `anchor` in any channel of the Space (the local-state commands carry no channel). */
  function findAnywhere(spaceId, anchor) {
    const space = context.memberSpace(spaceId);
    for (const channel of space.channels) {
      const record = (channel.threads ?? []).find((candidate) => candidate.anchor === anchor);
      if (record !== undefined) return { channel, record };
    }
    return refuse("scoped_not_found");
  }

  /**
   * A send naming `thread`: the thread must exist and be open to the local account, which then
   * follows it. Returns nothing; refuses as the backend's honest-client check would.
   */
  function admitSend(space, channel, anchor) {
    const thread = findByAnchor(channel, anchor);
    context.requirePermission(space, "send_in_threads");
    if (thread.archived || (thread.locked && !canManage(space))) refuse("scoped_rejected");
    thread.following = true;
  }

  return { commands, decorate, admitSend };
}
