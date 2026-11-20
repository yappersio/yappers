// Where the runner pane's "go to chat" leads (webxdc S6, an S5 leftover): a DM's conversation, a
// group's own page (a group is a Space whose one channel is its chat), or a Space channel -- an
// app room included.

import { buildConversationRoute, buildGroupRoute, buildSpaceChannelRoute } from "../../app/router/routeDescriptors";
import type { GroupInfo } from "../../bridge/groupsBridge";
import { groupDataSnapshot } from "../groups/groupData";
import type { WebxdcChat } from "./webxdcStore";

export function webxdcChatRoute(
  chat: WebxdcChat,
  groups: readonly Pick<GroupInfo, "groupId">[] = groupDataSnapshot().groups,
): string {
  if (chat.kind === "dm") return buildConversationRoute(chat.peerAccountId);
  return groups.some((group) => group.groupId === chat.roomId)
    ? buildGroupRoute(chat.roomId)
    : buildSpaceChannelRoute(chat.roomId, chat.channelId);
}
