// A voice call that ends without the person ending it (test round 1, wave 3; the one-call table's
// "leave the Space, get removed or banned, lose access, the channel or Space is deleted"): the
// backend drops this device from its voice channel and the voice panel goes with it, and the
// person is told why, in a quiet notice. The watcher follows the voice session: a channel that
// turns into none while no join or leave of this device runs is a loss. The reason comes from the
// Space and channel lists as they are after they were read again, since the same change that ended
// the call is what they are about to show: no longer a member of the Space, the channel gone, or
// (when neither list says) only that the call ended.

import type { MessageCatalog } from "../../i18n/types";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import type { ScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

export type VoiceLossReason = "space" | "channel" | "ended";

/** Why the call ended, from what the refreshed lists say (`null`: a list that was not read). */
export function voiceLossReason(lists: {
  spaceListed: boolean | null;
  channelListed: boolean | null;
}): VoiceLossReason {
  if (lists.spaceListed === false) return "space";
  if (lists.channelListed === false) return "channel";
  return "ended";
}

/** The words of the notice; a channel this device never learned the name of is told plainly. */
export function voiceLossText(
  text: MessageCatalog["calls"],
  reason: VoiceLossReason,
  names: { channel: string | null; space: string | null },
): string {
  if (names.channel === null) return text.noticeVoiceLostUnknown;
  if (reason === "space" && names.space !== null) {
    return text.noticeVoiceLostSpace(names.channel, names.space);
  }
  if (reason === "channel") return text.noticeVoiceLostChannel(names.channel);
  return text.noticeVoiceLost(names.channel);
}

export interface VoiceLossDependencies {
  store: ScopedVoiceStore;
  queryStore: ScopedSpaceQueryStore;
  /** Reads the Space list and the Space's channel list again. */
  refresh(spaceId: string): Promise<void>;
  messages(): MessageCatalog;
  notify(notice: { tone: "warning"; title: string; dedupeKey: string }): void;
}

interface JoinedChannel {
  spaceId: string;
  channelId: string;
  spaceName: string | null;
  channelName: string | null;
}

/** Follows the voice session until the returned stop is called. */
export function watchVoiceLoss(deps: VoiceLossDependencies): () => void {
  let joined: JoinedChannel | null = null;
  let stopped = false;

  /** The names the lists hold now, kept while the device is in the channel. */
  function namesOf(spaceId: string, channelId: string) {
    const entries = deps.queryStore.getState().entries;
    const spaces = entries[SCOPED_SPACE_LIST_KEY];
    const channels = entries[scopedChannelsKey(spaceId)];
    return {
      spaceName:
        spaces?.kind === "spaceList"
          ? (spaces.spaces.find((space) => space.spaceId === spaceId)?.name ?? null)
          : null,
      channelName:
        channels?.kind === "channels"
          ? (channels.channels.find((channel) => channel.channelId === channelId)?.name ?? null)
          : null,
    };
  }

  async function tell(lost: JoinedChannel) {
    await deps.refresh(lost.spaceId);
    if (stopped) return;
    const entries = deps.queryStore.getState().entries;
    const spaces = entries[SCOPED_SPACE_LIST_KEY];
    const channels = entries[scopedChannelsKey(lost.spaceId)];
    const reason = voiceLossReason({
      spaceListed:
        spaces?.kind === "spaceList" && spaces.status === "ready"
          ? spaces.spaces.some((space) => space.spaceId === lost.spaceId)
          : null,
      channelListed:
        channels?.kind === "channels" && channels.status === "ready"
          ? channels.channels.some((channel) => channel.channelId === lost.channelId)
          : null,
    });
    deps.notify({
      tone: "warning",
      title: voiceLossText(deps.messages().calls, reason, {
        channel: lost.channelName,
        space: lost.spaceName,
      }),
      dedupeKey: `voice-lost:${lost.spaceId}:${lost.channelId}`,
    });
  }

  /** Keeps the last names the lists gave: a list read again after the change no longer has them. */
  function remember(spaceId: string, channelId: string) {
    const names = namesOf(spaceId, channelId);
    joined = {
      spaceId,
      channelId,
      spaceName: names.spaceName ?? (joined?.spaceId === spaceId ? joined.spaceName : null),
      channelName:
        names.channelName ?? (joined?.channelId === channelId ? joined.channelName : null),
    };
  }

  function look() {
    const session = deps.store.getState();
    const channel = session.voice?.channel ?? null;
    if (channel !== null) {
      remember(channel.spaceId, channel.channelId);
      return;
    }
    if (joined === null) return;
    const lost = joined;
    joined = null;
    // A join or a leave of this device ends the channel by the person's own doing.
    if (session.pending === "leave" || session.pending === "join") return;
    // V1: the backend ended the call after its links stayed down; say exactly that once.
    if (session.voice?.call.notice === "connection_lost") {
      deps.notify({
        tone: "warning",
        title: deps.messages().calls.noticeVoiceConnectionLost,
        dedupeKey: `voice-connection-lost:${lost.spaceId}:${lost.channelId}`,
      });
      return;
    }
    void tell(lost);
  }

  look();
  const unsubscribe = deps.store.subscribe(look);
  const unsubscribeLists = deps.queryStore.subscribe(() => {
    if (joined !== null) remember(joined.spaceId, joined.channelId);
  });
  return () => {
    stopped = true;
    unsubscribe();
    unsubscribeLists();
  };
}
