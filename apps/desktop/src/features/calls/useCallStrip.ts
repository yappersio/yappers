import { useLocation, useNavigate } from "react-router";
import { useCurrentSession } from "../../state/session/currentSession";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { buildConversationRoute, buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useScopedVoiceStore, scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey, scopedVoiceParticipantsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../scopedSpaces/scopedVoiceActions";
import { dmCallStore, useDmCallStore } from "../messages/calls/dmCallStore";
import { dmCallHeldStage } from "../messages/calls/dmCallModel";
import { hangUpDmCall, toggleDmCallFlag } from "../messages/calls/dmCallActions";
import { useScopedNaming } from "../scopedSpaces/useScopedNaming";
import { voiceParticipantName } from "../scopedSpaces/voiceStageModel";
import { usePeerName } from "../messages/calls/dmCallPeer";
import { useGroups } from "../groups/groupData";
import { useLiveKeys } from "../screenShare/streamersStore";
import { useAnnouncedStreams } from "../screenShare/screenShareStore";
import { useShareState } from "../screenShare/useScreenShare";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";
import { useCallExpanded, setCallExpanded } from "./callPresentation";
import type { StreamPeer } from "../../bridge/screenShareBridge";

export interface CallPerson {
  peer: StreamPeer; name: string; local: boolean;
  muted: boolean; deafened: boolean; speaking: boolean; camera: boolean; screen: boolean;
}
export function useCallStrip() {
  const session = useCurrentSession(), { messages } = useI18n(), location = useLocation(), navigate = useNavigate();
  const accountId = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready" ? state.loadState.snapshot.account.accountId : "");
  const scoped = useScopedVoiceStore(state => state.accountId === accountId ? state.voice : null);
  const scopedBusy = useScopedVoiceStore(state => state.pending !== null);
  const speaking = useScopedVoiceStore(state => state.speakers);
  const dm = useDmCallStore(state => state.accountId === accountId ? state.state : null);
  const channel = dm?.call && dmCallHeldStage(dm.call) !== null ? undefined : scoped?.channel;
  const dmBusy = useDmCallStore(state => state.pending !== null);
  const dmSpeakers = useDmCallSpeakers(dm?.call?.callId ?? "");
  const peerName = usePeerName(dm?.call?.peerAccountId ?? "");
  const selfName = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.profile?.displayName ?? messages.voice.you : messages.voice.you);
  const groups = useGroups(accountId);
  const group = groups.groups.find(group => group.groupId === channel?.spaceId);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(channel?.spaceId ?? ""));
  const entry = useScopedSpaceQuery(accountId,
    scopedVoiceParticipantsKey(channel?.spaceId ?? "", channel?.channelId ?? ""));
  const naming = useScopedNaming(channel?.spaceId ?? "", entry?.kind === "voiceParticipants" ? entry.participants : []);
  const liveScreens = useLiveKeys(channel?.spaceId ?? "", channel?.channelId ?? "");
  const streams = useAnnouncedStreams(), share = useShareState();
  const call = dm?.call && dmCallHeldStage(dm.call) !== null ? dm.call : null;
  const key = channel ? `${accountId}:voice:${channel.joinId}` : `${accountId}:dm:${call?.callId}`;
  const chosenExpanded = useCallExpanded(key);
  const target = channel ? group ? `/messages/groups/${group.groupId}` :
    buildSpaceChannelRoute(channel.spaceId, channel.channelId) : buildConversationRoute(call?.peerAccountId ?? "");
  const expanded = chosenExpanded && location.pathname === target;
  const people: CallPerson[] = channel && entry?.kind === "voiceParticipants" ? entry.participants.map(p => ({
    peer: p, name: voiceParticipantName(p, naming), local: p.isLocal,
    muted: p.muted, deafened: p.deafened, camera: p.video,
    speaking: speaking.speakers.some(s => s.accountId === p.accountId && s.deviceId === p.deviceId),
    screen: liveScreens.has(`${p.accountId}:${p.deviceId}`) || streams.some(s => s.sharer.accountId === p.accountId && s.sharer.deviceId === p.deviceId &&
      s.info.source === "screen"),
  })) : call ? [
    { peer: { accountId, deviceId: "self" }, name: selfName, local: true,
      muted: dm!.muted, deafened: dm!.deafened, speaking: dmSpeakers.includes(accountId),
      camera: share.surface === "camera" && share.phase !== "idle", screen: share.surface !== "camera" && share.phase === "live" },
    { peer: streams.find(s => s.sharer.accountId === call.peerAccountId)?.sharer ??
      { accountId: call.peerAccountId, deviceId: call.peerAccountId }, name: peerName, local: false,
      muted: false, deafened: false, speaking: dmSpeakers.includes(call.peerAccountId),
      camera: streams.some(s => s.sharer.accountId === call.peerAccountId && s.info.source === "camera"),
      screen: streams.some(s => s.sharer.accountId === call.peerAccountId && s.info.source === "screen") },
  ] : [];
  if (!session || (!channel && !call)) return null;
  const name = channel ? group?.name ?? (channels?.kind === "channels" ?
    channels.channels.find(c => c.channelId === channel.channelId)?.name : null) ?? messages.voice.panelLabel : peerName;
  const ready = channel ? scoped!.mediaActive : call!.phase === "in_call";
  const times = entry?.kind === "voiceParticipants" ? entry.participants.map(p => p.sinceMs) : [];
  return { key, name, people, expanded, ready, busy: channel ? scopedBusy : dmBusy,
    canShare: channel ? channel.canShare : ready,
    muted: channel?.muted ?? dm!.muted, deafened: channel?.deafened ?? dm!.deafened,
    sinceMs: channel ? times.length ? Math.min(...times) : null : call!.connectedAtMs,
    status: (channel ? scoped!.mediaError : dm!.mediaError) ? messages.voice.connectedNoAudio :
      channel && scoped!.call.notice === "reconnecting" ? messages.voice.linkReconnecting :
        ready ? messages.calls.inCall : messages.calls.connecting,
    expand() { setCallExpanded(key, true);
      if (location.pathname !== target) void navigate(target, { state: productLocationState(accountId) }); },
    collapse() { setCallExpanded(key, false); },
    toggle(control: "mute" | "deafen") {
      if (channel) void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, control);
      else void toggleDmCallFlag(dmCallStore, control);
    },
    leave() { if (channel) void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore);
      else void hangUpDmCall(dmCallStore); },
  };
}
export type CallStripModel = NonNullable<ReturnType<typeof useCallStrip>>;
