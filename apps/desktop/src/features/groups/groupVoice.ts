import { joinGroupCall, type GroupInfo } from "../../bridge/groupsBridge";
import { joinScopedVoiceChannel } from "../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { currentSessions } from "../../state/session/currentSession";

/** Preserve the shared arbiter, voice ownership and controls over the fixed group room. */
export async function joinGroupConversationCall(info: GroupInfo, video = false): Promise<boolean> {
  const session = currentSessions.getSnapshot();
  if (!session?.current()) return false;
  await joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore,
    info.groupId, info.voiceChannelId, undefined, () => joinGroupCall(info.groupId, video), video);
  const current = scopedVoiceStore.getState(), channel = current.voice?.channel;
  return session.current() && current.accountId === session.accountId &&
    channel?.spaceId === info.groupId && channel.channelId === info.voiceChannelId;
}

const RECENT_RINGS = 64;
/** One notification per ring, with at most one video upgrade and no downgrade. */
export function takeRingNotification(seen: Map<string, boolean>, key: string, video: boolean) {
  const previous = seen.get(key);
  if (previous === true || previous === video) return false;
  seen.set(key, video);
  if (seen.size > RECENT_RINGS) seen.delete(seen.keys().next().value!);
  return true;
}
