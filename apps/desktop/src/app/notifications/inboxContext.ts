import type { ConversationEntry } from "../../features/messages/conversationStore";
import { conversationKey } from "../../features/messages/conversationStore";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type { InboxItem } from "./inboxModel";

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
  const excerpts = new Map<string, ReadonlyMap<string, string>>();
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
        let messages = excerpts.get(source.peer);
        if (!messages) {
          const entry = conversations[conversationKey(accountId, source.peer)];
          const indexed = new Map<string, string>();
          for (const message of entry?.messages ?? []) {
            indexed.set(`delivery:${message.deliveryId}`, message.text ?? "");
            indexed.set(`sequence:${message.archiveSeq}`, message.text ?? "");
          }
          messages = indexed;
          excerpts.set(source.peer, messages);
        }
        context = messages.get(`delivery:${source.delivery}`)
          || messages.get(`sequence:${source.sequence}`) || "";
      }
    } else if ("space" in source && source.space) {
      context = spaces.get(source.space) || context;
    }
    result.set(item.id, context);
  }
  return result;
}
