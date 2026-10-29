import { RECENT_MESSAGE_MS } from "./channelMessages";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { InboxEvent } from "./inboxModel";
import { channelMessageCursor } from "./inboxModel";
import { mentionsAny } from "./mentions";

export function backfillCandidates(channels: readonly ScopedChannelSummary[]) {
  return channels.filter((channel) => channel.channelType === "text" && channel.unreadCount > 0);
}

/** A bounded unread catch-up, independent of the peer's authored age; never ordinary messages. */
export function backfillMentions(input: {
  page: readonly ScopedMessage[];
  account: string;
  names: readonly (string | null)[];
  blocked: ReadonlySet<string>;
  cursor: string | null;
  space: string;
  channel: string;
  context: string;
  now: number;
  startedAt: number;
}): InboxEvent[] {
  return input.page.slice(0, 20).flatMap((message) => {
    if (
      (message.createdAtMs >= input.startedAt &&
        message.createdAtMs >= input.now - RECENT_MESSAGE_MS) ||
      message.content.kind !== "available" ||
      message.authorAccountId === input.account ||
      message.newcomer ||
      message.blockedAuthor ||
      input.blocked.has(message.authorAccountId) ||
      (input.cursor &&
        channelMessageCursor({
          createdAt: message.createdAtMs,
          message: message.createOperationId,
        }) <= input.cursor)
    )
      return [];
    const kind = message.roleMention
      ? "roleMention"
      : message.replyTo?.mentionsReader
        ? "reply"
        : mentionsAny(message.content.text ?? "", input.names)
          ? "mention"
          : null;
    if (!kind) return [];
    return [
      {
        id: `channel:${input.space}:${input.channel}:${message.createOperationId}`,
        kind,
        backfilled: true as const,
        at: input.now,
        actor: "",
        context: input.context,
        source: {
          type: "channel",
          space: input.space,
          channel: input.channel,
          message: message.createOperationId,
          createdAt: message.createdAtMs,
        },
        ext: { actorId: message.authorAccountId },
      },
    ];
  });
}
