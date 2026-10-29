import type { DmCall, DmCallState } from "../../bridge/dmCallsBridge";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";
import type { ShareControllerState } from "../screenShare/shareController";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { callPeople } from "./callPeopleModel";
import type { activeCallOwner } from "../screenShare/activeCallOwner";
import type { MessageCatalog } from "../../i18n/types";
import { buildConversationRoute, buildSpaceChannelRoute } from "../../app/router/routeDescriptors";
import { dmCallHeldStage } from "../messages/calls/dmCallModel";
import { dmCallStore } from "../messages/calls/dmCallStore";
import { hangUpDmCall, toggleDmCallFlag } from "../messages/calls/dmCallActions";
import { scopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../scopedSpaces/scopedVoiceActions";

export function callStripAdapter(
  owner: ReturnType<typeof activeCallOwner>, account: string, text: MessageCatalog,
) {
  if (!owner || owner.state.accountId !== account) return null;
  if (owner.kind === "scoped") {
    const { channel, voice, state } = owner;
    return {
      key: `${account}:voice:${channel.joinId}`,
      target: buildSpaceChannelRoute(channel.spaceId, channel.channelId),
      scope: { kind: "scoped", spaceId: channel.spaceId, channelId: channel.channelId,
        ready: voice.mediaActive } as const,
      ready: voice.mediaActive, canShare: channel.canShare, busy: state.pending !== null,
      muted: channel.muted, deafened: channel.deafened, mediaError: voice.mediaError,
      status: voice.mediaError ? text.voice.connectedNoAudio :
        voice.call.notice === "reconnecting" ? text.voice.linkReconnecting :
          voice.mediaActive ? text.calls.inCall : text.calls.connecting,
      toggle: (flag: "mute" | "deafen") =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, flag),
      leave: () => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore),
    };
  }
  const { call, state } = owner;
  if (dmCallHeldStage(call) === null) return null;
  const ready = call.phase === "in_call";
  return {
    key: `${account}:dm:${call.callId}`, target: buildConversationRoute(call.peerAccountId),
    scope: { kind: "dm", callId: call.callId, ready } as const,
    ready, canShare: ready, busy: state.pending !== null,
    muted: state.state.muted, deafened: state.state.deafened, mediaError: state.state.mediaError,
    status: state.state.mediaError ? text.voice.connectedNoAudio :
      ready ? text.calls.inCall : text.calls.connecting,
    toggle: (flag: "mute" | "deafen") => void toggleDmCallFlag(dmCallStore, flag),
    leave: () => void hangUpDmCall(dmCallStore),
  };
}

export function dmCallPeople(call: DmCall, dm: DmCallState,
  accountId: string, selfName: string, peerName: string,
  share: ShareControllerState, streams: readonly AnnouncedStream[]) {
    const peer = streams.find(stream => stream.sharer.accountId === call.peerAccountId)?.sharer;
    const sinceMs = call.connectedAtMs ?? call.startedAtMs;
    const own: ScopedVoiceParticipant = {
      accountId, deviceId: "self", displayName: selfName, isLocal: true,
      muted: dm.muted, deafened: dm.deafened,
      video: share.surface === "camera" && share.phase !== "idle",
      sinceMs, blocked: false, link: null,
    };
    return callPeople([own, { ...own, accountId: call.peerAccountId,
      deviceId: peer?.deviceId ?? call.peerAccountId, displayName: peerName, isLocal: false,
      muted: false, deafened: false, video: streams.some(stream =>
        stream.sharer.accountId === call.peerAccountId && stream.info.source === "camera"),
    }], call.phase === "in_call", person => person.displayName ?? selfName,
      share.phase === "live" && share.surface !== "camera"
        ? new Set([`${accountId}:self`]) : new Set(), streams);
}
