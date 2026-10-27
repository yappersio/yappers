// Which messages of a Space channel are news (plan slice T5). Pure: the channel's newest page and
// what the watcher has already looked at go in; the messages to tell the reader about come out.
//
// An invalidation names the channel, never the message, so the watcher reads the newest page and
// compares it with the message ids it remembers for the channel. A message is news when it is new
// to the watcher, someone else wrote it (never the reader, never another device of the reader's
// account), the reader did not block its author, its content can be read (a message whose key or
// content is still on its way is looked at again on a later event, so it is told with its text
// once that arrives), and it is recent: a page full of history that only just synced is not news.
// The first time the watcher sees a channel it has nothing to compare with, and takes only the
// newest message of the page, the one the event most likely came from.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

/** Older than this a message is not news: peers' clocks differ by up to five minutes, plus a sync. */
export const RECENT_MESSAGE_MS = 600_000;
/** The newest messages read per channel event. */
export const CHANNEL_PAGE_LIMIT = 20;
/** The message ids remembered per channel. */
export const MAX_SEEN_MESSAGES = 200;

/** What the watcher remembers of one channel: the ids of the messages it has looked at. */
export interface ChannelSeen {
  ids: ReadonlySet<string>;
}

export interface NewChannelMessagesInput {
  /** `undefined` the first time the channel is seen. */
  seen: ChannelSeen | undefined;
  /** The channel's newest page, newest first. */
  page: readonly ScopedMessage[];
  localAccountId: string;
  blockedAuthors: ReadonlySet<string>;
  nowMs: number;
}

export interface NewChannelMessages {
  /** The messages to tell the reader about, newest first. */
  fresh: ScopedMessage[];
  /**
   * An unseen foreign message too old for the live path arrived: history that synced late, which
   * only the mention catch-up can report, so this look must not count as live.
   */
  late: boolean;
  seen: ChannelSeen;
}

/** A message whose content is settled: readable, deleted or unreadable for good, not on its way. */
function settled(message: ScopedMessage): boolean {
  return message.content.kind !== "keyPending" && message.content.kind !== "contentPending";
}

export function detectNewChannelMessages(input: NewChannelMessagesInput): NewChannelMessages {
  const { seen, page, localAccountId, blockedAuthors, nowMs } = input;
  const compare = (a:ScopedMessage,b:ScopedMessage) => a.createdAtMs-b.createdAtMs ||
    (a.createOperationId<b.createOperationId?-1:a.createOperationId>b.createOperationId?1:0);
  // Own interactions refer to an exact admitted message cursor, not the reaction's timestamp. Only
  // one new to the watcher reads through: a foreign message that arrives after an own one the
  // watcher already looked at came later, whatever its author's clock says, and is news.
  let ownThrough:ScopedMessage|undefined;
  for (const message of page) if (message.content.kind==="available" && !message.blockedAuthor &&
      (seen === undefined || !seen.ids.has(message.messageId)) &&
      !blockedAuthors.has(message.authorAccountId) &&
      (message.authorAccountId===localAccountId || message.reactions.some(reaction=>reaction.reactedByMe)) &&
      (ownThrough===undefined || compare(message,ownThrough)>0)) ownThrough=message;
  const isNews = (message: ScopedMessage) =>
    message.content.kind === "available" &&
    message.authorAccountId !== localAccountId &&
    (ownThrough===undefined || compare(message,ownThrough)>0) &&
    !blockedAuthors.has(message.authorAccountId) &&
    nowMs - message.createdAtMs <= RECENT_MESSAGE_MS;
  const newest = page[0];
  const fresh =
    seen === undefined
      ? newest !== undefined && isNews(newest)
        ? [newest]
        : []
      : page.filter((message) => !seen.ids.has(message.messageId) && isNews(message));
  const late =
    seen !== undefined &&
    page.some(
      (message) =>
        !seen.ids.has(message.messageId) &&
        message.content.kind === "available" &&
        message.authorAccountId !== localAccountId &&
        !blockedAuthors.has(message.authorAccountId) &&
        nowMs - message.createdAtMs > RECENT_MESSAGE_MS,
    );

  const ids = new Set(seen?.ids);
  for (let index = page.length - 1; index >= 0; index -= 1) {
    if (!settled(page[index])) continue;
    ids.delete(page[index].messageId);
    ids.add(page[index].messageId);
  }
  while (ids.size > MAX_SEEN_MESSAGES) {
    const oldest = ids.values().next();
    if (oldest.done === true) break;
    ids.delete(oldest.value);
  }
  return { fresh, late, seen: { ids } };
}
