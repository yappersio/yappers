import { groupDataSnapshot } from "../../features/groups/groupData";
// The conversation the window shows right now, read from the memory router's location: a
// notification for it is redundant while the window is focused (plan slice T5). Only a route that
// names one counts: `/spaces/:spaceId/channels/:channelId` and `/messages/classic/:peerAccountId`.
// A Space route without a channel follows in the URL an instant later (the scene lands on a
// channel and the URL follows), so it names nothing. On `/workspaces` the focused, visible window's
// conversation counts (`workspaceConversation.ts`).

import { productRoutePaths } from "../router/routeDescriptors";
import { workspaceConversation } from "./workspaceConversation";

export type OpenConversation =
  | { kind: "channel"; spaceId: string; channelId: string }
  | { kind: "direct"; peerAccountId: string };

const SPACES_SEGMENT = productRoutePaths.spaces.slice(1);
const MESSAGES_SEGMENT = productRoutePaths.messages.slice(1);
const WORKSPACES_SEGMENT = productRoutePaths.workspaces.slice(1);

function decode(segment: string): string | null {
  try {
    const value = decodeURIComponent(segment);
    return value.length === 0 ? null : value;
  } catch {
    return null;
  }
}

/** The conversation `pathname` shows, or `null` on any other route. */
export function openConversationOf(pathname: string): OpenConversation | null {
  const segments = pathname.split("/").filter((segment) => segment.length > 0);
  if (segments[0] === SPACES_SEGMENT && segments.length === 4 && segments[2] === "channels") {
    const spaceId = decode(segments[1]);
    const channelId = decode(segments[3]);
    return spaceId === null || channelId === null ? null : { kind: "channel", spaceId, channelId };
  }
  if (segments[0] === MESSAGES_SEGMENT && segments.length === 3 && segments[1] === "classic") {
    const peerAccountId = decode(segments[2]);
    return peerAccountId === null ? null : { kind: "direct", peerAccountId };
  }
  if (segments[0] === MESSAGES_SEGMENT && segments.length === 3 && segments[1] === "groups") {
    const id = decode(segments[2]);
    const group = groupDataSnapshot().groups.find(g => g.groupId === id);
    return group ? { kind: "channel", spaceId: group.groupId, channelId: group.textChannelId } : null;
  }
  if (segments[0] === WORKSPACES_SEGMENT) return workspaceConversation();
  return null;
}

/** Whether `open` is the channel `channelId` of Space `spaceId`. */
export function isChannelOpen(
  open: OpenConversation | null,
  spaceId: string,
  channelId: string,
): boolean {
  return open?.kind === "channel" && open.spaceId === spaceId && open.channelId === channelId;
}

/** Whether `open` is the direct conversation with `peerAccountId`. */
export function isDirectOpen(open: OpenConversation | null, peerAccountId: string): boolean {
  return open?.kind === "direct" && open.peerAccountId === peerAccountId;
}
