import type { ContactSnapshot } from "../../../bridge/backend";
import { scopedVoiceParticipantsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { scopedAuthor, scopedMemberNames } from "../../scopedSpaces/scopedTimelineAdapter";

/**
 * Who shares a screen in a voice room, by name (test 0.0.1 #15b): you, a friend, or the room's
 * member as the room's participant list names them, never a raw id while a name is known.
 */
export function sharerName(peerAccountId: string, room: { spaceId: string; channelId: string },
  local: { accountId: string; name: string | null; youLabel: string },
  contacts: readonly ContactSnapshot[]): string {
  const entry = scopedSpaceQueryStore.getState()
    .entries[scopedVoiceParticipantsKey(room.spaceId, room.channelId)];
  return scopedAuthor(peerAccountId, {
    localAccountId: local.accountId, localName: local.name, youLabel: local.youLabel, contacts,
    memberNames: scopedMemberNames(entry?.kind === "voiceParticipants" ? entry.participants : []),
  }).name;
}
