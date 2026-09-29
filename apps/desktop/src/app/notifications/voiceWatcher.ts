// Voice join and leave cues (plan slice T5), for the voice channel the reader is in. Two things
// make a sound: the reader's own device joining or leaving a channel (a cue that it worked), and
// someone else joining or leaving the channel the reader is in. The first read of this device's
// voice state, and the first fresh read of a channel's participants after joining, are baselines:
// a room that is already full is not "joining". Participants come from the query store, where the
// channel's `spaceChannel` invalidation keeps them current once they are cached; joining a channel
// fetches them anew (whatever was cached before the join may be old) and only reads made after
// that count.

import type { ScopedVoiceChannel } from "../../bridge/scopedVoiceBridge";
import { scopedVoiceParticipantsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { decideVoice } from "./notificationDecision";
import { voiceChanges } from "./voiceChanges";
import type { Watcher, WatcherContext } from "./watcherContext";

type Room = Pick<ScopedVoiceChannel, "spaceId" | "channelId">;

function sameRoom(left: Room | null, right: Room | null): boolean {
  return left?.spaceId === right?.spaceId && left?.channelId === right?.channelId;
}

export function createVoiceWatcher(context: WatcherContext): Watcher {
  const { deps } = context;

  return {
    start() {
      /** Whether this device's voice state has been read at least once. */
      let known = false;
      let room: Room | null = null;
      /** The other devices in the room at the last fresh read; `null` before the first. */
      let present: ReadonlySet<string> | null = null;
      /** The participants entry last looked at, so an unchanged store update is skipped. */
      let looked: object | null = null;

      const cue = (channel: Room, kind: "voiceJoin" | "voiceLeave") =>
        context.deliver(decideVoice(context.preferences(), channel, kind), null);

      const lookAtParticipants = () => {
        if (room === null) return;
        const key = scopedVoiceParticipantsKey(room.spaceId, room.channelId);
        const entry = deps.queryStore.getState().entries[key];
        if (entry?.kind !== "voiceParticipants" || entry.status !== "ready" || entry === looked) {
          return;
        }
        looked = entry;
        const changes = voiceChanges(present, entry.participants, context.accountId);
        present = changes.devices;
        if (changes.joined > 0) cue(room, "voiceJoin");
        if (changes.left > 0) cue(room, "voiceLeave");
      };

      const enter = (next: Room) => {
        room = { spaceId: next.spaceId, channelId: next.channelId };
        present = null;
        const key = scopedVoiceParticipantsKey(next.spaceId, next.channelId);
        looked = deps.queryStore.getState().entries[key] ?? null;
        void deps.fetchVoiceParticipants(next.spaceId, next.channelId).catch(() => undefined);
      };

      const lookAtVoice = () => {
        const voice = deps.voiceStore.getState().voice;
        if (voice === null) return;
        const next: Room | null = voice.channel;
        if (!known) {
          known = true;
          if (next !== null) enter(next);
          return;
        }
        if (sameRoom(room, next)) return;
        const left = room;
        room = null;
        present = null;
        looked = null;
        if (next !== null) {
          enter(next);
          cue(next, "voiceJoin");
        } else if (left !== null) {
          cue(left, "voiceLeave");
        }
      };

      lookAtVoice();
      const stopVoice = deps.voiceStore.subscribe(lookAtVoice);
      const stopParticipants = deps.queryStore.subscribe(lookAtParticipants);
      return () => {
        stopVoice();
        stopParticipants();
      };
    },
  };
}
