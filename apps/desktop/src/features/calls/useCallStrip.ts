import { useMemo } from "react";
import { useLocation, useNavigate } from "react-router";
import { useCurrentSession } from "../../state/session/currentSession";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { buildConversationRoute, buildSpaceChannelRoute,
  productLocationState } from "../../app/router/routeDescriptors";
import { useScopedVoiceStore, scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey,
  scopedVoiceParticipantsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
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
import { callPeople, type CallScope } from "./callPeopleModel";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { useCallExpanded, setCallExpanded } from "./callPresentation";

const NO_PARTICIPANTS: readonly ScopedVoiceParticipant[] = [];
export function useCallStrip() {
  const session = useCurrentSession(), { messages } = useI18n();
  const location = useLocation(), navigate = useNavigate();
  const accountId = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId : "");
  const scoped = useScopedVoiceStore(state => state.accountId === accountId ? state.voice : null);
  const scopedBusy = useScopedVoiceStore(state => state.pending !== null);
  const dm = useDmCallStore(state => state.accountId === accountId ? state.state : null);
  const channel = dm?.call && dmCallHeldStage(dm.call) !== null ? undefined : scoped?.channel;
  const dmBusy = useDmCallStore(state => state.pending !== null);
  const peerName = usePeerName(dm?.call?.peerAccountId ?? "");
  const selfName = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.profile?.displayName ?? messages.voice.you
      : messages.voice.you);
  const groups = useGroups(accountId);
  const group = groups.groups.find(group => group.groupId === channel?.spaceId);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(channel?.spaceId ?? ""));
  const entry = useScopedSpaceQuery(accountId,
    scopedVoiceParticipantsKey(channel?.spaceId ?? "", channel?.channelId ?? ""));
  const participants = entry?.kind === "voiceParticipants" ? entry.participants : NO_PARTICIPANTS;
  const naming = useScopedNaming(channel?.spaceId ?? null, participants);
  const liveScreens = useLiveKeys(channel?.spaceId ?? "", channel?.channelId ?? "");
  const streams = useAnnouncedStreams(), share = useShareState();
  const call = dm?.call && dmCallHeldStage(dm.call) !== null ? dm.call : null;
  const key = channel ? `${accountId}:voice:${channel.joinId}` : `${accountId}:dm:${call?.callId}`;
  const chosenExpanded = useCallExpanded(key);
  const target = channel ? group ? `/messages/groups/${group.groupId}` :
    buildSpaceChannelRoute(channel.spaceId, channel.channelId)
    : buildConversationRoute(call?.peerAccountId ?? "");
  const expanded = chosenExpanded && location.pathname === target;
  const ready = channel ? scoped!.mediaActive : call?.phase === "in_call";
  const scope = useMemo<CallScope>(() => channel ? {
    kind: "scoped", spaceId: channel.spaceId, channelId: channel.channelId, ready,
  } : { kind: "dm", callId: call?.callId ?? "", ready },
  [channel?.spaceId, channel?.channelId, call?.callId, ready]);
  const people = useMemo(() => {
    if (channel) return callPeople(participants, ready,
      person => voiceParticipantName(person, naming), liveScreens, streams);
    if (!call) return [];
    const peer = streams.find(stream => stream.sharer.accountId === call.peerAccountId)?.sharer;
    const sinceMs = call.connectedAtMs ?? call.startedAtMs;
    const own: ScopedVoiceParticipant = {
      accountId, deviceId: "self", displayName: selfName, isLocal: true,
      muted: dm!.muted, deafened: dm!.deafened,
      video: share.surface === "camera" && share.phase !== "idle",
      sinceMs, blocked: false, link: null,
    };
    return callPeople([own, { ...own, accountId: call.peerAccountId,
      deviceId: peer?.deviceId ?? call.peerAccountId, displayName: peerName, isLocal: false,
      muted: false, deafened: false, video: streams.some(stream =>
        stream.sharer.accountId === call.peerAccountId && stream.info.source === "camera"),
    }], ready, person => person.displayName!,
      share.phase === "live" && share.surface !== "camera"
        ? new Set([`${accountId}:self`]) : new Set(), streams);
  }, [participants, ready, naming, liveScreens, streams, channel !== undefined, call,
    accountId, selfName, peerName, dm?.muted, dm?.deafened, share.surface, share.phase]);
  if (!session || (!channel && !call)) return null;
  const name = channel ? group?.name ?? (channels?.kind === "channels" ?
    channels.channels.find(c => c.channelId === channel.channelId)?.name : null)
      ?? messages.voice.panelLabel : peerName;
  return { key, name, people, scope, expanded, ready, flagsDisabled: false,
    mediaError: channel ? scoped!.mediaError : dm!.mediaError,
    busy: channel ? scopedBusy : dmBusy,
    canShare: channel ? channel.canShare : ready,
    muted: channel?.muted ?? dm!.muted, deafened: channel?.deafened ?? dm!.deafened,
    sinceMs: channel ? people[0]?.sinceMs ?? null : call!.connectedAtMs,
    status: (channel ? scoped!.mediaError : dm!.mediaError) ? messages.voice.connectedNoAudio :
      channel && scoped!.call.notice === "reconnecting" ? messages.voice.linkReconnecting :
        ready ? messages.calls.inCall : messages.calls.connecting,
    expand() { setCallExpanded(key, true);
      if (location.pathname !== target) {
        void navigate(target, { state: productLocationState(accountId) });
      }
    },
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
