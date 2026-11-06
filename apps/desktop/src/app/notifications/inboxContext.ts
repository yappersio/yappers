import type { ConversationEntry } from "../../features/messages/conversationStore";
import { conversationKey } from "../../features/messages/conversationStore";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type { InboxItem } from "./inboxModel";

/**
 * The query and conversation keys `inboxContexts` reads for `items`, so a reader can select
 * those entries alone (`pickEntries`) instead of re-rendering on every cache change.
 */
export function inboxContextKeys(
  items: readonly InboxItem[],
  accountId: string,
): { queries: readonly string[]; conversations: readonly string[] } {
  const queries = new Set([SCOPED_SPACE_LIST_KEY]);
  const conversations = new Set<string>();
  for (const { source } of items) {
    if (source.type === "channel") queries.add(scopedChannelsKey(source.space));
    else if (source.type === "direct") conversations.add(conversationKey(accountId, source.peer));
  }
  return { queries: [...queries], conversations: [...conversations] };
}

/** The entries of `record` under `keys` (absent ones left out): a `useShallow` selection. */
export function pickEntries<Entry>(
  record: Readonly<Record<string, Entry>>,
  keys: readonly string[],
): Record<string, Entry> {
  const picked: Record<string, Entry> = {};
  for (const key of keys) {
    const entry = record[key];
    if (entry !== undefined) picked[key] = entry;
  }
  return picked;
}

/** Index only the source keys used by this inbox, once per owner/cache change. */
export function inboxContexts(
  items: readonly InboxItem[],
  entries: Readonly<Record<string, ScopedQueryEntry>>,
  conversations: Readonly<Record<string, Pick<ConversationEntry, "messages">>>,
  accountId: string,
  showContent: boolean,
): ReadonlyMap<string, string> {
  const list = entries[SCOPED_SPACE_LIST_KEY];
  const spaces = new Map(
    list?.kind === "spaceList" ? list.spaces.map((space) => [space.spaceId, space.name]) : [],
  );
  const channels = new Map<string, ReadonlyMap<string, string>>();
  const result = new Map<string, string>();
  for (const item of items) {
    const source = item.source;
    let context = item.context;
    if (source.type === "channel") {
      let names = channels.get(source.space);
      if (!names) {
        const entry = entries[scopedChannelsKey(source.space)];
        names = new Map(
          entry?.kind === "channels"
            ? entry.channels.map((channel) => [channel.channelId, channel.name])
            : [],
        );
        channels.set(source.space, names);
      }
      const channel = names.get(source.channel);
      if (channel) context = [spaces.get(source.space), `#${channel}`].filter(Boolean).join(" · ");
    } else if (source.type === "direct") {
      context = "";
      if (showContent) {
        const entry = conversations[conversationKey(accountId, source.peer)];
        const message = entry?.messages.find((message) =>
          message.deliveryId === source.delivery || message.archiveSeq === source.sequence,
        );
        context = message?.text ?? "";
      }
    } else if ("space" in source && source.space) {
      context = spaces.get(source.space) || context;
    }
    result.set(item.id, context);
  }
  return result;
}
