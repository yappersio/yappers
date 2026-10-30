// One-click Watch in a Space voice channel (T13, SS5; `docs/design/screen-share.md`, "Watching"):
// the LIVE badge or the Watch button of a sharer in a voice channel. It joins the channel first
// when this device is not in it, as Discord does -- following the one-call rules, so a DM call or
// a share of this device in the way is asked about (`features/calls/callArbiter.ts`) -- and then
// asks the sharer to send.
//
//   - One flow at a time: a second click while one runs (the join can take a moment) is ignored.
//   - The person may decline the arbiter's question, or the join may fail: then nothing else
//     happens; the join tells its own refusal.
//   - The sharer may have stopped while the join ran: the streamers are read again, and a stream
//     that ended is told ("The stream ended before you could watch"), not asked for.
//   - The call may have moved on meanwhile (another join): the watch is not made for a channel
//     this device has left.
//   - `beforeWatch` opens the voice stage of the channel, so the stream shows where the person
//     clicked from.

import type { StreamPeer } from "../../bridge/screenShareBridge";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { callMessages } from "../../i18n/callMessages";
import { callMediaRuntime } from "../calls/callMediaRuntime";
import { peerKey, streamers, streamersKey } from "../screenShare/streamersStore";

import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { joinScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceStore } from "./scopedVoiceStore";

export interface ChannelWatchTarget {
  spaceId: string;
  channelId: string;
  sharer: StreamPeer;
}

/**
 * `watching`: the watch is going. `cancelled`: the person declined the question, the join failed,
 * or this device is no longer in the channel. `ended`: the sharer stopped meanwhile. `failed`: the
 * watch was refused (and told). `ignored`: another flow was running.
 */
export type ChannelWatchResult = "watching" | "cancelled" | "ended" | "failed" | "ignored";

/** What the flow reaches beyond the stores; the tests pass fakes. */
export interface ChannelWatchDependencies {
  inChannel(spaceId: string, channelId: string): boolean;
  join(spaceId: string, channelId: string): Promise<void>;
  /** Whether `sharer` is live in the channel now, read afresh. */
  isLive(target: ChannelWatchTarget): Promise<boolean>;
  watch(sharer: StreamPeer): Promise<boolean>;
  text(): MessageCatalog["screenShare"];
  notify(notice: { tone: "info" | "warning"; title: string }): void;
}

const productionDependencies: ChannelWatchDependencies = {
  inChannel(spaceId, channelId) {
    const channel = scopedVoiceStore.getState().voice?.channel ?? null;
    return channel?.spaceId === spaceId && channel.channelId === channelId;
  },
  join: (spaceId, channelId) =>
    joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId),
  async isLive({ spaceId, channelId, sharer }) {
    await streamers.fetch(spaceId, channelId);
    const entry = streamers.store.getState().entries[streamersKey(spaceId, channelId)];
    // A read that failed cannot tell: the watch itself finds out.
    if (entry === undefined || entry.status === "error") return true;
    return entry.streamers.some((streamer) => peerKey(streamer) === peerKey(sharer));
  },
  watch: (sharer) => callMediaRuntime.watchScreen(sharer),
  text: () => callMessages().screenShare,
  notify: (notice) => void toast.show(notice),
};

let running = false;

export async function watchInChannel(
  target: ChannelWatchTarget,
  beforeWatch: () => void = () => undefined,
  dependencies: ChannelWatchDependencies = productionDependencies,
): Promise<ChannelWatchResult> {
  if (running) return "ignored";
  running = true;
  try {
    const { spaceId, channelId, sharer } = target;
    if (!dependencies.inChannel(spaceId, channelId)) {
      await dependencies.join(spaceId, channelId);
      if (!dependencies.inChannel(spaceId, channelId)) return "cancelled";
    }
    beforeWatch();
    if (!(await dependencies.isLive(target))) {
      dependencies.notify({
        tone: "info",
        title: dependencies.text().streamEndedBeforeWatch,
      });
      return "ended";
    }
    // The person may have moved on while the streamers were read.
    if (!dependencies.inChannel(spaceId, channelId)) return "cancelled";
    return (await dependencies.watch(sharer)) ? "watching" : "failed";
  } finally {
    running = false;
  }
}

/** Watches the device of a live tile or row (fire and forget: the flow tells its own news). */
export function watchVoiceTile(
  spaceId: string,
  channelId: string,
  device: { accountId: string; deviceId: string },
  beforeWatch?: () => void,
): void {
  const sharer = { accountId: device.accountId, deviceId: device.deviceId };
  void watchInChannel({ spaceId, channelId, sharer }, beforeWatch);
}
