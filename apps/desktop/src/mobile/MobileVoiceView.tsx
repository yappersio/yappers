import { useEffect, type ReactNode } from "react";
import { HeadphoneOff, Headphones, Mic, MicOff, PhoneOff } from "lucide-react";
import { useNavigate } from "react-router";
import { productRoutePaths, productLocationState } from "../app/router/routeDescriptors";
import { scopedVoiceParticipantsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../features/scopedSpaces/scopedVoiceParticipantsQuery";
import { joinScopedVoiceChannel, leaveScopedVoiceChannel, retryScopedVoiceMedia, toggleScopedVoiceFlag } from "../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useScopedNaming } from "../features/scopedSpaces/useScopedNaming";
import { scopedAuthor } from "../features/scopedSpaces/scopedTimelineAdapter";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import { MobileHeaderBack } from "./MobileHeaderBack";
import { MobileAudioRouteButton } from "./MobileVoiceBar";
import { useMobileAudio } from "./useMobileAudio";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import { MobileVoicePeer } from "./MobileVoicePeer";
import { streamers, useLiveKeys } from "../features/screenShare/streamersStore";
import { useWatchState } from "../features/screenShare/useScreenShare";
import { watchStageShown } from "../features/screenShare/watchController";
import { watchVoiceTile } from "../features/scopedSpaces/scopedScreenShareActions";
import "./MobileVoice.css";
const EMPTY:readonly import("../bridge/scopedVoiceBridge").ScopedVoiceParticipant[]=[];

/** A native-sized voice presentation over the same query, command and session owners. */
export function MobileVoiceView({accountId,spaceId,channelId,channelName,onInvite,renderStream}:{accountId:string;spaceId:string;channelId:string;channelName:string;onInvite:(()=>void)|null;renderStream:(name:string)=>ReactNode}) {
  const {messages}=useI18n();const copy=useMobileVoiceCopy();const navigate=useNavigate();
  const bound=useScopedVoiceStore(state=>state.accountId===accountId);
  const voice=useScopedVoiceStore(state=>state.accountId===accountId?state.voice:null);const pending=useScopedVoiceStore(state=>state.accountId===accountId?state.pending:null);const error=useScopedVoiceStore(state=>state.accountId===accountId?state.errorCode:null);const speaking=useScopedVoiceStore(state=>state.speakers);
  const entry=useScopedSpaceQuery(accountId,scopedVoiceParticipantsKey(spaceId,channelId));const participants=entry?.kind==="voiceParticipants"?entry.participants:EMPTY;
  const naming=useScopedNaming(spaceId,participants);const joined=voice?.channel?.spaceId===spaceId&&voice.channel.channelId===channelId;
  const liveStreams=useLiveKeys(spaceId,channelId);const watch=useWatchState();const watched=watch.sharer??watch.ended?.sharer??null;
  const watchedPerson=joined&&watched?participants.find(person=>person.accountId===watched.accountId&&person.deviceId===watched.deviceId):undefined;
  const watching=watchedPerson!==undefined&&watchStageShown(watch);
  const live=joined&&voice.mediaActive;const audio=useMobileAudio(`${accountId}:${spaceId}:${channelId}`,live);
  useEffect(()=>{if(bound){void fetchScopedVoiceParticipants(scopedSpaceQueryStore,spaceId,channelId);void streamers.fetch(spaceId,channelId);}},[accountId,spaceId,channelId,bound]);
  const status=joined?voice?.mediaError?copy.reconnecting:voice.mediaActive?copy.connection:copy.connecting:pending==="join"?copy.connecting:copy.notJoined;
  const knownSpeaking=live&&speaking.spaceId===spaceId&&speaking.channelId===channelId;
  const loading=entry===null||entry.status==="loading";const busy=!bound||pending!==null;
  const muted=live&&audio.state?.active?audio.state.muted:voice?.channel?.muted??false;
  const syncing=live&&audio.state?.active===true&&audio.state.muted!==voice?.channel?.muted;
  const alone=joined&&!loading&&entry?.status==="ready"&&participants.every(person=>person.accountId===accountId);
  return <section className="mobile-voice-view" data-mobile-full-call-view="true">
    <MobileHeaderBack onBack={()=>void navigate(productRoutePaths.spaces,{state:productLocationState(accountId)})}/>
    <MobileHeaderPrimary><div data-mobile-voice-header="" className="mobile-voice-header"><strong dir="auto">{channelName}</strong><small>{status}</small></div></MobileHeaderPrimary>
    <div className="mobile-voice-body">
      {watching&&watchedPerson&&renderStream(scopedAuthor(watchedPerson.accountId,naming).kind==="id"?copy.participant:scopedAuthor(watchedPerson.accountId,naming).name)}
      {loading&&<div className="mobile-voice-tiles">{[0,1,2].map(key=><HubSkeleton key={key} shape="rect"/>)}</div>}
      {!loading&&<div className="mobile-voice-tiles" role="list" aria-label={copy.participants}>{participants.map(person=>{
        const author=scopedAuthor(person.accountId,naming);const name=author.kind==="id"?copy.participant:author.name;
        const personMuted=person.isLocal&&joined?muted:person.muted;
        const personDeafened=person.isLocal&&joined?voice.channel!.deafened:person.deafened;
        const speaks=!personMuted&&knownSpeaking&&speaking.speakers.some(row=>row.accountId===person.accountId&&row.deviceId===person.deviceId);
        return <div key={`${person.accountId}:${person.deviceId}`} className="mobile-voice-person" role="listitem" data-speaking={speaks||undefined}>
          {person.isLocal?<div className="mobile-voice-avatar"><HubAvatar seed={person.accountId} name={name} size="lg" standalone={false}/></div>
            :<MobileVoicePeer key={`${accountId}:${person.accountId}`} accountId={accountId} peerAccountId={person.accountId} name={name} className="mobile-voice-avatar"><HubAvatar seed={person.accountId} name={name} size="lg" standalone={false}/></MobileVoicePeer>}
          <strong dir="auto">{name}</strong>
          <span className="mobile-voice-person-flags">{personMuted&&<MicOff size={18} aria-label={messages.voice.muted}/>} {personDeafened&&<HeadphoneOff size={18} aria-label={messages.voice.deafened}/>}</span>
          {!person.isLocal&&liveStreams.has(`${person.accountId}:${person.deviceId}`)&&<HubButton variant="secondary" onClick={()=>watchVoiceTile(spaceId,channelId,person)}>{messages.screenShare.watch}</HubButton>}
        </div>;
      })}</div>}
      {alone&&<div className="mobile-voice-alone"><p>{copy.alone}</p>{onInvite&&<HubButton variant="secondary" onClick={onInvite}>{messages.scopedSpaces.invitePeople}</HubButton>}</div>}
      {entry?.status==="error"&&<div className="mobile-voice-notice" role="alert"><p>{copy.participantsFailed}</p><HubButton variant="secondary" onClick={()=>void fetchScopedVoiceParticipants(scopedSpaceQueryStore,spaceId,channelId)}>{copy.retry}</HubButton></div>}
      {(error||joined&&voice?.mediaError)&&<div role="alert"><p>{error?messages.scopedSpaces.errorMessage(error):messages.voice.mediaError(voice!.mediaError!)}</p><HubButton onClick={()=>void (joined?retryScopedVoiceMedia(scopedVoiceStore):joinScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore,spaceId,channelId))} disabled={busy}>{copy.retry}</HubButton></div>}
      {live&&audio.state?.bluetoothPermissionNeeded&&<p className="mobile-voice-notice">{copy.bluetoothPermission}</p>}
      {audio.error&&<p className="mobile-voice-notice" role="alert">{copy.routeFailed}</p>}
      {live&&audio.state?.idleMuted&&<p className="mobile-voice-notice" role="status">{copy.idleMuted}</p>}
    </div>
    <footer className="mobile-voice-controls">
      {joined?<>
        <HubIconButton label={muted?copy.unmute:messages.voice.mute} pressed={muted} icon={muted?<MicOff/>:<Mic/>} disabled={busy||syncing} onClick={()=>void toggleScopedVoiceFlag(scopedVoiceStore,scopedSpaceQueryStore,"mute")}/>
        <HubIconButton label={voice.channel!.deafened?copy.undeafen:messages.voice.deafen} pressed={voice.channel!.deafened} icon={voice.channel!.deafened?<HeadphoneOff/>:<Headphones/>} disabled={busy||syncing} onClick={()=>void toggleScopedVoiceFlag(scopedVoiceStore,scopedSpaceQueryStore,"deafen")}/>
        <MobileAudioRouteButton audio={audio}/>
        <HubIconButton label={messages.voice.leaveShort} tone="danger" data-mobile-voice-leave="" icon={<PhoneOff/>} disabled={busy} onClick={()=>void leaveScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore)}/>
      </>:<HubButton variant="primary" disabled={busy} onClick={()=>void joinScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore,spaceId,channelId)}>{copy.notJoined}</HubButton>}
    </footer>
  </section>;
}
