import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";
import type { ShareControllerState } from "../screenShare/shareController";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { callPeople } from "./callPeopleModel";
import { callRequestKey, type activeCallOwner } from "./activeCallOwner";
import type { MessageCatalog } from "../../i18n/types";
import { buildConversationRoute, buildSpaceChannelRoute } from "../../app/router/routeDescriptors";
import { dmCallDisplay, dmCallHeldStage } from "../messages/calls/dmCallModel";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { hangUpDmCall, toggleDmCallFlag } from "../messages/calls/dmCallActions";
import { callConnectionLost } from "../scopedSpaces/voiceStatusModel";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../scopedSpaces/scopedVoiceActions";

export function callStripAdapter(
  owner: ReturnType<typeof activeCallOwner>, account: string, text: MessageCatalog,
  offline = false,
) {
  if (!owner || owner.state.accountId !== account) return null;
  if (owner.kind === "scoped") {
    const { channel, voice, state } = owner;
    return {
      key: callRequestKey(account, channel),
      target: buildSpaceChannelRoute(channel.spaceId, channel.channelId),
      scope: { kind: "scoped", spaceId: channel.spaceId, channelId: channel.channelId,
        ready: voice.mediaActive } as const,
      ready: voice.mediaActive, canShare: channel.canShare, busy: state.pending !== null,
      muted: channel.muted, deafened: channel.deafened, mediaError: voice.mediaError,
      status: offline || callConnectionLost(voice.call.notice) ? text.voice.connectionLostReconnecting
        : voice.mediaError ? text.voice.connectedNoAudio
          : voice.mediaActive ? text.calls.inCall : text.calls.connecting,
      leaveLabel: text.voice.leaveShort,
      toggle: (flag: "mute" | "deafen") =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, flag),
      leave: () => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore),
    };
  }
  const { call, state } = owner;
  const held = dmCallHeldStage(call);
  if (held === null) return null;
  const ready = call.phase === "in_call";
  // The strip says what the panel says: a call that still rings out is Calling or Ringing.
  const display = dmCallDisplay(held, state.state.mediaError);
  return {
    key: callRequestKey(account, call), target: buildConversationRoute(call.peerAccountId),
    scope: { kind: "dm", callId: call.callId, ready } as const,
    // Either side of a DM may send video: the Camera key shows while ringing, disabled until ready.
    ready, canShare: true, busy: state.pending !== null,
    muted: state.state.muted, deafened: state.state.deafened, mediaError: state.state.mediaError,
    status: offline && (display === "connected" || display === "connecting" || display === "no_audio")
      ? text.voice.connectionLostReconnecting : { calling: text.calls.calling, ringing: text.calls.ringing,
      connecting: text.calls.connecting, connected: text.calls.inCall,
      no_audio: text.voice.connectedNoAudio }[display],
    leaveLabel: held === "calling" || held === "ringing"
      ? text.calls.cancelCall : text.voice.leaveShort,
    toggle: (flag: "mute" | "deafen") => void toggleDmCallFlag(dmCallStore, flag),
    leave: () => void hangUpDmCall(dmCallStore),
  };
}

export function dmCallPeople(call: DmCall, dm: DmCallState,
  accountId: string, selfName: string, peerName: string,
  share: ShareControllerState, camera: ShareControllerState,
  streams: readonly AnnouncedStream[]) {
  const peer = streams.find(stream => stream.sharer.accountId === call.peerAccountId)?.sharer;
  const sinceMs = call.connectedAtMs ?? call.startedAtMs;
  const own: ScopedVoiceParticipant = {
    accountId, deviceId: "self", displayName: selfName, isLocal: true,
    muted: dm.muted, deafened: dm.deafened,
    video: camera.surface === "camera" && camera.phase !== "idle",
    sinceMs, blocked: false, link: null,
  };
  return callPeople([own, { ...own, accountId: call.peerAccountId,
    deviceId: peer?.deviceId ?? call.peerAccountId, displayName: peerName, isLocal: false,
    muted: false, deafened: false, video: streams.some(stream =>
      stream.sharer.accountId === call.peerAccountId && stream.track === "camera"),
  }], call.phase === "in_call", person => person.displayName ?? selfName,
    share.phase === "live" && share.surface !== "camera"
      ? new Set([`${accountId}:self`]) : new Set(), streams);
}
