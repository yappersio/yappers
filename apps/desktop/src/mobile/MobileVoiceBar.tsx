import { useGroups } from "../features/groups/groupData";
import { createContext, useContext } from "react";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { AudioLines, Bluetooth, HeadphoneOff, Headphones, Mic, MicOff, Phone, PhoneOff, Volume2 } from "lucide-react";
import { useNavigate } from "react-router";
import type { ScopedVoiceChannel, ScopedVoiceState } from "../bridge/scopedVoiceBridge";
import type { DmCallState } from "../bridge/dmCallsBridge";
import { buildConversationRoute, buildSpaceChannelRoute, productLocationState } from "../app/router/routeDescriptors";
import { useScopedVoiceStore, scopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useScopedSpaceQuery, scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { toggleScopedVoiceFlag, leaveScopedVoiceChannel } from "../features/scopedSpaces/scopedVoiceActions";
import { useDmCallStore, dmCallStore } from "../features/messages/calls/dmCallStore";
import { dmCallHeldStage } from "../features/messages/calls/dmCallModel";
import { toggleDmCallFlag, hangUpDmCall } from "../features/messages/calls/dmCallActions";
import { usePeerName } from "../features/messages/calls/dmCallPeer";
import { useI18n } from "../i18n/I18nProvider";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useMobileAudio } from "./useMobileAudio";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import { useMobilePersonName } from "./mobilePeopleCopy";
import "./MobileVoice.css";

export const MobileVoiceContext = createContext<{ accountId: string; spaces: readonly ScopedSpaceSummary[] } | null>(null);

/** Global top strip backed by the existing one-call stores and guarded commands. */
export function MobileVoiceBar() {
  const owner = useContext(MobileVoiceContext);
  const voice = useScopedVoiceStore(state => state.voice);
  const voiceAccount = useScopedVoiceStore(state => state.accountId);
  const voicePending = useScopedVoiceStore(state => state.pending !== null);
  const dm = useDmCallStore(state => state.state);
  const dmAccount = useDmCallStore(state => state.accountId);
  const dmPending = useDmCallStore(state => state.pending !== null);
  if (!owner) return null;
  if (voiceAccount === owner.accountId && voice?.channel) return <SpaceVoiceBar key={`${owner.accountId}:${voice.channel.spaceId}:${voice.channel.channelId}`} accountId={owner.accountId} voice={voice} channel={voice.channel} busy={voicePending} />;
  if (dmAccount === owner.accountId && dm.call && dmCallHeldStage(dm.call) !== null) return <DmVoiceBar key={`${owner.accountId}:${dm.call.callId}`} accountId={owner.accountId} state={dm} busy={dmPending} />;
  return null;
}

function SpaceVoiceBar({ accountId, voice, channel, busy }: { accountId: string; voice: ScopedVoiceState; channel: ScopedVoiceChannel; busy: boolean }) {
  const { messages } = useI18n(); const copy = useMobileVoiceCopy(); const navigate = useNavigate();
  const group = useGroups(accountId).groups.find(g => g.groupId === channel.spaceId && g.voiceChannelId === channel.channelId);
  const entry = useScopedSpaceQuery(accountId, scopedChannelsKey(channel.spaceId));
  const name = group?.name ?? (entry?.kind === "channels" ? entry.channels.find(row => row.channelId === channel.channelId)?.name ?? copy.voiceChannel : copy.voiceChannel);
  const audio = useMobileAudio(`${accountId}:space:${channel.spaceId}:${channel.channelId}`, voice.mediaActive);
  const muted = voice.mediaActive && audio.state?.active ? audio.state.muted : channel.muted;
  const syncing = voice.mediaActive && audio.state?.active === true && audio.state.muted !== channel.muted;
  const phase = voice.mediaError ? copy.reconnecting : voice.mediaActive ? copy.connection : copy.connecting;
  const micStatus = muted ? copy.micOff : voice.mediaActive && audio.state?.active && audio.state.captureActive ? copy.micOn : copy.micWaiting;
  return <div className="mobile-native-voice-bar" role="group" aria-label={messages.voice.kickerVoice}>
    <button type="button" className="mobile-native-voice-bar-name" aria-label={`${copy.openCall}: ${name}`} onClick={() => void navigate(group ? `/messages/groups/${group.groupId}` : buildSpaceChannelRoute(channel.spaceId, channel.channelId), { state: productLocationState(accountId) })}>
      <strong dir="auto">{name}</strong><small>{voice.mediaActive && !voice.mediaError ? micStatus : phase}</small>
    </button>
    <HubIconButton label={muted ? copy.unmute : messages.voice.mute} pressed={muted} icon={muted ? <MicOff /> : <Mic />} disabled={busy || syncing} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")} />
    <HubIconButton label={channel.deafened ? copy.undeafen : messages.voice.deafen} pressed={channel.deafened} icon={channel.deafened ? <HeadphoneOff /> : <Headphones />} disabled={busy || syncing} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "deafen")} />
    <MobileAudioRouteButton audio={audio} />
    <HubIconButton label={messages.voice.leaveShort} tone="danger" data-mobile-voice-leave="" icon={<PhoneOff />} disabled={busy} onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)} />
    {(audio.error || voice.mediaActive && audio.state?.idleMuted) && <p className="mobile-voice-bar-notice" role={audio.error ? "alert" : "status"}>{audio.error ? copy.routeFailed : copy.idleMuted}</p>}
  </div>;
}

function DmVoiceBar({ accountId, state, busy }: { accountId: string; state: DmCallState; busy: boolean }) {
  const call = state.call!; const { messages } = useI18n(); const copy = useMobileVoiceCopy(); const navigate = useNavigate();
  const name = useMobilePersonName(usePeerName(call.peerAccountId), call.peerAccountId);
  const audio = useMobileAudio(`${accountId}:dm:${call.callId}`, state.mediaActive);
  const muted = state.mediaActive && audio.state?.active ? audio.state.muted : state.muted;
  const syncing = state.mediaActive && audio.state?.active === true && audio.state.muted !== state.muted;
  const held = dmCallHeldStage(call);
  const phase = held === "calling" || held === "ringing" ? copy.calling : state.mediaError ? copy.reconnecting : state.mediaActive ? copy.connection : copy.connecting;
  const micStatus = muted ? copy.micOff : state.mediaActive && audio.state?.active && audio.state.captureActive ? copy.micOn : copy.micWaiting;
  return <div className="mobile-native-voice-bar" role="group" aria-label={messages.calls.panelLabel}>
    <button type="button" className="mobile-native-voice-bar-name" aria-label={`${copy.openCall}: ${name}`} onClick={() => void navigate(buildConversationRoute(call.peerAccountId), { state: productLocationState(accountId) })}>
      <strong dir="auto">{name}</strong><small>{state.mediaActive && !state.mediaError ? micStatus : phase}</small>
    </button>
    <HubIconButton label={muted ? copy.unmute : messages.voice.mute} pressed={muted} icon={muted ? <MicOff /> : <Mic />} disabled={busy || syncing} onClick={() => void toggleDmCallFlag(dmCallStore, "mute")} />
    <HubIconButton label={state.deafened ? copy.undeafen : messages.voice.deafen} pressed={state.deafened} icon={state.deafened ? <HeadphoneOff /> : <Headphones />} disabled={busy || syncing} onClick={() => void toggleDmCallFlag(dmCallStore, "deafen")} />
    <MobileAudioRouteButton audio={audio} />
    <HubIconButton label={messages.calls.hangUpLabel(name)} tone="danger" data-mobile-voice-leave="" icon={<PhoneOff />} disabled={busy} onClick={() => void hangUpDmCall(dmCallStore)} />
    {(audio.error || state.mediaActive && audio.state?.idleMuted) && <p className="mobile-voice-bar-notice" role={audio.error ? "alert" : "status"}>{audio.error ? copy.routeFailed : copy.idleMuted}</p>}
  </div>;
}

export function MobileAudioRouteButton({ audio }: { audio: ReturnType<typeof useMobileAudio> }) {
  const copy = useMobileVoiceCopy(); const route = audio.live ? audio.state?.route : null;
  const icon = route === "speaker" ? <Volume2 /> : route === "earpiece" ? <Phone /> : route === "wired" ? <Headphones /> : route === "bluetooth" ? <Bluetooth /> : <AudioLines />;
  return <HubIconButton label={`${copy.output}: ${route ? copy[route] : copy.other}`} pressed={audio.live && (audio.state?.speaker ?? false)} icon={icon} disabled={!audio.live || audio.busy || !audio.state?.active || !audio.state.supported} onClick={() => void audio.toggle()} />;
}
