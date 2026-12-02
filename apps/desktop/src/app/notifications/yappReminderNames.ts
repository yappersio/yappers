// The chat a Yapp reminder's title names (2026-11-29): how this device already names the friend,
// the group or the Space channel, read from the stores the notices use. A chat the device has no
// name for yet reads as the app's own name.

import { groupDataSnapshot } from "../../features/groups/groupData";
import { friendName } from "../../features/people/personName";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import type { MessageCatalog } from "../../i18n/types";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { readReadyAccount } from "./readAccount";
import type { ReminderPlace } from "./yappReminders";

export function reminderChatName(accountId: string, target: ReminderPlace, messages: MessageCatalog): string {
  const toast = messages.notifications.toast;
  if (target.kind === "direct") {
    const contact = readReadyAccount(canonicalStore, accountId)?.contacts
      .find((candidate) => candidate.accountId === target.peerAccountId);
    return contact === undefined ? toast.lockedTitle : friendName(contact, messages);
  }
  const group = groupDataSnapshot().groups.find((candidate) => candidate.groupId === target.spaceId);
  if (group !== undefined) return group.name || toast.lockedTitle;
  const { entries } = scopedSpaceQueryStore.getState();
  const list = entries[SCOPED_SPACE_LIST_KEY];
  const space = list?.kind === "spaceList" ? list.spaces.find((candidate) => candidate.spaceId === target.spaceId) : undefined;
  const channels = entries[scopedChannelsKey(target.spaceId)];
  const channel = channels?.kind === "channels"
    ? channels.channels.find((candidate) => candidate.channelId === target.channelId)
    : undefined;
  if (space === undefined) return toast.lockedTitle;
  return channel === undefined ? space.name : toast.channelTitle(space.name, channel.name);
}
