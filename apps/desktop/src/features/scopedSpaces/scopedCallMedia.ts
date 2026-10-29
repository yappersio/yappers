import { useEffect, useRef } from "react";
import { currentSessions } from "../../state/session/currentSession";
import { prepareCameraWatches } from "../../bridge/screenShareBridge";
import { scopedVoiceSetVideo } from "../../bridge/scopedVoiceBridge";
import { callMediaRuntime, type CallMediaRuntime } from "../calls/callMediaRuntime";
import { bindCallMedia } from "../calls/useCallMedia";
import { streamers } from "../screenShare/streamersStore";
import { screenShareStore } from "../screenShare/screenShareStore";
import { useScreenShareCapabilities } from "../screenShare/useScreenShare";
import { dmCallHeldStage } from "../messages/calls/dmCallModel";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore, useScopedVoiceStore, nextScopedVoiceGeneration, type ScopedVoiceStore } from "./scopedVoiceStore";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedChannelPermissionsKey, scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { refreshScopedVoiceState } from "./scopedVoiceActions";
import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";

export function bindScopedCallMedia(store: ScopedVoiceStore, runtime: CallMediaRuntime,
  facts: () => { available: boolean | null; visible: boolean; participants: readonly StreamPeer[];
    streams: readonly AnnouncedStream[]; cameraHints?: readonly StreamPeer[]; cap: 2 | 4 },
  publish: typeof scopedVoiceSetVideo = scopedVoiceSetVideo,
  prepare: typeof prepareCameraWatches = prepareCameraWatches) {
  let queued = Promise.resolve(), observedJoin: string | null = null;
  const binding = bindCallMedia(runtime, () => {
    const state = store.getState(), channel = state.voice?.channel, now = facts();
    const dm = dmCallStore.getState().state.call;
    if (!channel || (dm && dmCallHeldStage(dm) !== null)) return { session: null, visible: false };
    const current = () => store.getState().activation === state.activation &&
      store.getState().voice?.channel?.joinId === channel.joinId && store.getState().pending !== "leave";
    const synchronizeCamera = (on: boolean) => {
        const sent = queued.then(async () => {
          if (on && !current()) return;
          const generation = nextScopedVoiceGeneration();
          const response = await publish(channel.joinId, on);
          if (store.getState().activation === state.activation &&
            store.getState().voice?.channel?.joinId === channel.joinId) {
            store.getState().applyVoice(generation, response);
          }
        });
        queued = sent.catch(() => undefined);
        return sent;
    };
    if (observedJoin !== channel.joinId) {
      observedJoin = channel.joinId;
      // A restored native hint is not a new local camera grant.
      if (channel.video && state.cameraJoinId !== channel.joinId && state.pending !== "join") {
        void synchronizeCamera(false).catch(() => undefined);
      }
    }
    return { visible: now.visible, session: {
      key: `${state.accountId}:${state.activation}:${channel.joinId}`,
      requestKey: `${state.accountId}:voice:${channel.joinId}`,
      ready: state.voice!.mediaActive, cancelled: state.pending === "leave",
      requested: channel.video, granted: channel.video && state.cameraJoinId === channel.joinId,
      mayShare: channel.canShare, ...now, current,
      synchronizeCamera,
      prepareReception: peers => prepare(channel.joinId, peers),
    } };
  });
  const stopStore = store.subscribe((next, before) => {
    if (next.voice !== before.voice || next.activation !== before.activation ||
      next.pending !== before.pending || next.cameraJoinId !== before.cameraJoinId) binding.update();
  });
  return { update: binding.update, stop() { stopStore(); binding.stop(); } };
}

export function useScopedCallMedia(): void {
  const capabilities = useScreenShareCapabilities(), available = useRef<boolean | null>(null);
  available.current = capabilities === null ? null : capabilities.cameraPreset !== null;
  const binding = useRef<ReturnType<typeof bindScopedCallMedia> | null>(null);
  const account = useScopedVoiceStore(state => state.accountId);
  const channel = useScopedVoiceStore(state => state.voice?.channel);
  useEffect(() => {
    if (channel) {
      void fetchScopedVoiceParticipants(scopedSpaceQueryStore, channel.spaceId, channel.channelId);
      void fetchScopedChannelPermissions(scopedSpaceQueryStore, channel.spaceId, channel.channelId);
      void streamers.fetch(channel.spaceId, channel.channelId);
    }
  }, [account, channel?.spaceId, channel?.channelId, channel?.joinId]);
  useEffect(() => {
    const media = bindScopedCallMedia(scopedVoiceStore, callMediaRuntime, () => {
      const channel = scopedVoiceStore.getState().voice?.channel;
      const entry = channel ? scopedSpaceQueryStore.getState().entries[
        scopedVoiceParticipantsKey(channel.spaceId, channel.channelId)] : null;
      return { available: available.current,
        visible: currentSessions.getSnapshot()?.accountId === scopedVoiceStore.getState().accountId &&
          document.visibilityState !== "hidden",
        participants: entry?.kind === "voiceParticipants" ? entry.participants
          .filter(person => !person.isLocal && !person.blocked) : [],
        streams: screenShareStore.getState().state.streams,
        cameraHints: entry?.kind === "voiceParticipants" ? entry.participants
          .filter(person => person.video && !person.isLocal && !person.blocked) : [],
        cap: isMobileRuntime() ? 2 : 4 };
    });
    binding.current = media;
    const stopQueries = scopedSpaceQueryStore.subscribe((next, previous) => {
      const channel = scopedVoiceStore.getState().voice?.channel;
      if (!channel) return;
      const participants = scopedVoiceParticipantsKey(channel.spaceId, channel.channelId);
      const permissions = scopedChannelPermissionsKey(channel.spaceId, channel.channelId);
      if (next.entries[permissions] !== previous.entries[permissions]) void refreshScopedVoiceState(scopedVoiceStore);
      if (next.entries[participants] !== previous.entries[participants]) media.update();
    });
    const releases = [screenShareStore.subscribe(media.update), stopQueries,
      currentSessions.subscribe(media.update), dmCallStore.subscribe(media.update)];
    document.addEventListener("visibilitychange", media.update);
    return () => { document.removeEventListener("visibilitychange", media.update);
      releases.forEach(release => release()); media.stop(); binding.current = null; };
  }, []);
  useEffect(() => binding.current?.update(), [capabilities]);
}
