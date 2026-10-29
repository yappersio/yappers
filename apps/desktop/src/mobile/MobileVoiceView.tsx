import { memo, useEffect, type ReactNode } from "react";
import { HeadphoneOff, MicOff, MonitorPlay, UserPlus } from "lucide-react";
import { useNavigate } from "react-router";
import { buildSpaceChannelRoute, productRoutePaths, productLocationState } from "../app/router/routeDescriptors";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey, scopedVoiceParticipantsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { landingChannel } from "../features/scopedSpaces/spaceLanding";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../features/scopedSpaces/scopedVoiceParticipantsQuery";
import { joinScopedVoiceWithCamera, joinScopedVoiceChannel, leaveScopedVoiceChannel, retryScopedVoiceMedia, toggleScopedVoiceFlag } from "../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useScopedNaming } from "../features/scopedSpaces/useScopedNaming";
import { scopedAuthor } from "../features/scopedSpaces/scopedTimelineAdapter";
import { scopedVoiceDeviceKey, scopedVoiceSpeaksIn } from "../features/scopedSpaces/scopedVoiceModel";
import { VOICE_STAGE_MAX_TILES } from "../features/scopedSpaces/voiceStageModel";
import type { ScopedVoiceParticipant } from "../bridge/scopedVoiceBridge";
import { useCamera } from "../features/screenShare/cameraHooks";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import { MobileHeaderBack } from "./MobileHeaderBack";
import { MobileVoiceControls } from "./MobileVoiceControls";
import { useMobileCallElapsed } from "./useMobileCallElapsed";
import { MobileSpaceArt } from "./MobileSpaceArt";
import { useMobileSlot } from "../shared/theme/mobileKit";
import { useSwitcherItems } from "../app/shell/SwitcherHost";
import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { useMobileAudio } from "./useMobileAudio";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import { MobileVoicePeer } from "./MobileVoicePeer";
import { streamers, useLiveKeys } from "../features/screenShare/streamersStore";
import { useWatchState } from "../features/screenShare/useScreenShare";
import { watchStageShown } from "../features/screenShare/watchController";
import { watchVoiceTile } from "../features/scopedSpaces/scopedScreenShareActions";
import "./MobileVoice.css";
const EMPTY:readonly ScopedVoiceParticipant[]=[];

/**
 * One other person's card. It reads its own speaking flag, so a speaker change (up to ten a
 * second) or the call clock's tick renders no other card. A tap anywhere on it opens their
 * volume sheet (`mobile-voice-person-hit` covers the card; Watch sits above it).
 */
const MobileVoiceCard=memo(function MobileVoiceCard({accountId,spaceId,channelId,person,name,live,streaming}:{accountId:string;spaceId:string;channelId:string;person:ScopedVoiceParticipant;name:string;live:boolean;streaming:boolean}) {
  const {messages}=useI18n();
  const speaks=useScopedVoiceStore(state=>live&&!person.muted&&scopedVoiceSpeaksIn(state.speakers,spaceId,channelId,scopedVoiceDeviceKey(person.accountId,person.deviceId)));
  const link=person.link;
  const path=link?.state==="connected"?link.path:link?.state;
  const pathLabel=path==="direct"?messages.voice.pathDirect:path==="relayed"?messages.voice.pathRelayed:
    path==="retrying"?messages.voice.linkReconnecting:path==="dialing"||path==="awaiting_peer"?messages.voice.linkConnecting:null;
  return <div className="mobile-voice-person" role="listitem" data-speaking={speaks||undefined}>
    <div className="mobile-voice-avatar"><HubAvatar seed={person.accountId} name={name} size="xl" standalone={false}/></div>
    <strong dir="auto" data-user-text="">{name}</strong>
    {pathLabel&&<span className="mobile-voice-path" data-path={path??undefined}>{pathLabel}</span>}
    {(person.muted||person.deafened)&&<span className="mobile-voice-person-flags">{person.muted&&<MicOff size={18} aria-label={messages.voice.muted}/>} {person.deafened&&<HeadphoneOff size={18} aria-label={messages.voice.deafened}/>}</span>}
    {streaming&&<HubIconButton label={messages.screenShare.watch} icon={<MonitorPlay />} onClick={()=>watchVoiceTile(spaceId,channelId,person)}/>}
    <MobileVoicePeer key={`${accountId}:${person.accountId}`} accountId={accountId} peerAccountId={person.accountId} name={name} className="mobile-voice-person-hit"/>
  </div>;
});

/** A native-sized voice presentation over the same query, command and session owners. */
export function MobileVoiceView({accountId,spaceId,channelId,channelName,onInvite,renderStream,canStream}:{accountId:string;spaceId:string;channelId:string;channelName:string;canStream:boolean;onInvite:(()=>void)|null;renderStream:(name:string)=>ReactNode}) {
  const camera=useCamera();
  const {messages}=useI18n();const copy=useMobileVoiceCopy();const navigate=useNavigate();
  const bound=useScopedVoiceStore(state=>state.accountId===accountId);
  const voice=useScopedVoiceStore(state=>state.accountId===accountId?state.voice:null);const pending=useScopedVoiceStore(state=>state.accountId===accountId?state.pending:null);const error=useScopedVoiceStore(state=>state.accountId===accountId?state.errorCode:null);
  const entry=useScopedSpaceQuery(accountId,scopedVoiceParticipantsKey(spaceId,channelId));const participants=entry?.kind==="voiceParticipants"?entry.participants:EMPTY;
  const naming=useScopedNaming(spaceId,participants);const joined=voice?.channel?.spaceId===spaceId&&voice.channel.channelId===channelId;
  const liveStreams=useLiveKeys(spaceId,channelId);const watch=useWatchState();const watched=watch.sharer??watch.ended?.sharer??null;
  const watchedPerson=joined&&watched?participants.find(person=>person.accountId===watched.accountId&&person.deviceId===watched.deviceId):undefined;
  const watching=watchedPerson!==undefined&&watchStageShown(watch);
  const live=joined&&voice.mediaActive;const audio=useMobileAudio(`${accountId}:${spaceId}:${channelId}`,live);
  useEffect(()=>{if(bound){void fetchScopedVoiceParticipants(scopedSpaceQueryStore,spaceId,channelId);void streamers.fetch(spaceId,channelId);}},[accountId,spaceId,channelId,bound]);
  const status=joined?voice?.mediaError?copy.reconnecting:voice.mediaActive?copy.connection:copy.connecting:pending==="join"?copy.connecting:copy.notJoined;
  const loading=entry===null||entry.status==="loading";const busy=!bound||pending!==null;
  const muted=live&&audio.state?.active?audio.state.muted:voice?.channel?.muted??false;
  const syncing=live&&audio.state?.active===true&&audio.state.muted!==voice?.channel?.muted;
  const alone=joined&&!loading&&entry?.status==="ready"&&participants.every(person=>person.accountId===accountId);
  const local=participants.find(person=>person.isLocal);
  const selfName=useCanonicalStore(state=>state.loadState.kind==="ready"&&state.loadState.snapshot.account.state==="ready"&&state.loadState.snapshot.account.accountId===accountId?state.loadState.snapshot.account.profile?.displayName??null:null);
  const elapsed=useMobileCallElapsed(joined?local?.sinceMs??null:null);
  const list=useScopedSpaceQuery(accountId,SCOPED_SPACE_LIST_KEY);
  const spaces=list?.kind==="spaceList"?list.spaces:[];
  const switcher=useSwitcherItems({accountId,spaces,listStatus:list?.status==="error"?"error":list?.status==="loading"||!list?"loading":"ready"});
  const artItem=switcher.items.flatMap(item=>item.kind==="space"?[item]:item.kind==="group"?item.children:[]).find(item=>item.spaceId===spaceId);
  const others=participants.filter(person=>!person.isLocal);
  const count=others.length+(joined||local?1:0);
  // Cards up to the desktop stage's tile cap; past it the looks list everyone in compact rows.
  const crowd=count>VOICE_STAGE_MAX_TILES?"list":"cards";
  const VoiceStage=useMobileSlot("MobileVoiceStage");
  const channelsEntry=useScopedSpaceQuery(accountId,scopedChannelsKey(spaceId));
  // Back leaves the room, not the Space (Discord): the Space's text channel with its channel list open; the call
  // stays in the bar. Without a text channel it falls back to the Spaces list.
  const back=()=>{const text=channelsEntry?.kind==="channels"?landingChannel(spaceId,channelsEntry.channels):null;
    void navigate(text===null?productRoutePaths.spaces:buildSpaceChannelRoute(spaceId,text),{state:text===null?productLocationState(accountId):{...productLocationState(accountId),drawer:"left"}});};
  return <section className="mobile-voice-view" data-mobile-full-call-view="true" data-kit-stage={VoiceStage ? "" : undefined}>
    {VoiceStage && artItem && <div className="mobile-voice-stage-art" aria-hidden="true"><VoiceStage place={artItem.place} participants={count}/></div>}
    <MobileHeaderBack onBack={back}/>
    <MobileHeaderPrimary><div data-mobile-voice-header="" className="mobile-voice-header"><strong dir="auto" data-user-text="">{channelName}</strong></div></MobileHeaderPrimary>
    <div className="mobile-voice-body">
      <header className="mobile-voice-summary">
        <div className="mobile-voice-summary-copy"><p>{copy.liveCall}</p><h1 dir="auto" data-user-text={artItem?.name==null?undefined:""}>{artItem?.name??copy.voiceChannel}</h1>
          <div className="mobile-voice-summary-status"><span className="mobile-voice-status-dot" data-live={live||undefined}/><span>{status}</span>{elapsed&&<span className="mobile-voice-elapsed" role="timer" aria-live="off">{elapsed}</span>}{live&&audio.state?.active&&audio.state.route&&<span>{copy[audio.state.route]}</span>}</div>
        </div>
        {artItem&&<div className="mobile-voice-summary-art"><MobileSpaceArt item={artItem}/></div>}
        {/* One room header: who is here closes the same plate as the room and this device's state. */}
        <div className="mobile-voice-section-heading"><h2>{copy.inCall}</h2><span>{loading?"…":count}</span></div>
      </header>
      {watching&&watchedPerson&&renderStream(scopedAuthor(watchedPerson.accountId,naming).kind==="id"?copy.participant:scopedAuthor(watchedPerson.accountId,naming).name)}
      {loading&&<div className="mobile-voice-tiles">{[0,1,2].map(key=><HubSkeleton key={key} shape="rect"/>)}</div>}
      <div className="mobile-voice-tiles" role="list" aria-label={copy.participants} data-crowd={crowd}>
        {(joined||local)&&<div className="mobile-voice-person" role="listitem" data-self="true" data-speaking={!muted&&audio.localSpeaking||undefined}>
          <div className="mobile-voice-avatar"><HubAvatar seed={accountId} name={selfName??copy.you} size="xl" standalone={false}/></div>
          <strong dir="auto" data-user-text={selfName==null?undefined:""}>{selfName??copy.you}</strong><span className="mobile-voice-self-label">{copy.you}</span>
          <span className="mobile-voice-path" data-path="self">{messages.voice.pathSelf}</span>
          {(muted||voice?.channel?.deafened)&&<span className="mobile-voice-person-flags">{muted&&<MicOff size={18} aria-label={messages.voice.muted}/>} {voice?.channel?.deafened&&<HeadphoneOff size={18} aria-label={messages.voice.deafened}/>}</span>}
        </div>}
        {!loading&&others.map(person=>{const author=scopedAuthor(person.accountId,naming);
          return <MobileVoiceCard key={`${person.accountId}:${person.deviceId}`} accountId={accountId} spaceId={spaceId} channelId={channelId} person={person}
            name={author.kind==="id"?copy.participant:author.name} live={live} streaming={liveStreams.has(`${person.accountId}:${person.deviceId}`)}/>;})}
        {alone&&onInvite&&<div className="mobile-voice-invite-card"><UserPlus size={24} aria-hidden="true"/><p>{copy.aloneShort}</p><HubButton variant="secondary" onClick={onInvite}>{copy.inviteShort}</HubButton></div>}
      </div>
      {alone&&!onInvite&&<p className="mobile-voice-alone">{copy.aloneShort}</p>}
      {entry?.status==="error"&&<div className="mobile-voice-notice" role="alert"><p>{copy.participantsFailed}</p><HubButton variant="secondary" onClick={()=>void fetchScopedVoiceParticipants(scopedSpaceQueryStore,spaceId,channelId)}>{copy.retry}</HubButton></div>}
      {(error||joined&&voice?.mediaError)&&<div role="alert"><p>{error?messages.scopedSpaces.errorMessage(error):messages.voice.mediaError(voice!.mediaError!)}</p><HubButton onClick={()=>void (joined?retryScopedVoiceMedia(scopedVoiceStore):joinScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore,spaceId,channelId))} disabled={busy}>{copy.retry}</HubButton></div>}
      {live&&audio.state?.bluetoothPermissionNeeded&&<p className="mobile-voice-notice">{copy.bluetoothPermission}</p>}
      {audio.error&&<p className="mobile-voice-notice" role="alert">{copy.routeFailed}</p>}
      {live&&audio.state?.idleMuted&&<p className="mobile-voice-notice" role="status">{copy.idleMuted}</p>}
    </div>
    <footer className="mobile-voice-footer">
      {joined?<MobileVoiceControls muted={muted} deafened={voice.channel!.deafened} disabled={busy} flagsDisabled={syncing} audio={audio}
        onMute={()=>void toggleScopedVoiceFlag(scopedVoiceStore,scopedSpaceQueryStore,"mute")} onDeafen={()=>void toggleScopedVoiceFlag(scopedVoiceStore,scopedSpaceQueryStore,"deafen")} onLeave={()=>void leaveScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore)}/>
        :<div className="call-join-actions"><HubButton variant="primary" disabled={busy} onClick={()=>void joinScopedVoiceChannel(scopedVoiceStore,scopedSpaceQueryStore,spaceId,channelId)}>{participants.some(person=>person.video)?messages.voice.joinVideo:messages.voice.joinVoice}</HubButton>
          {camera.available&&canStream&&<HubButton disabled={busy} onClick={()=>void joinScopedVoiceWithCamera(scopedVoiceStore,scopedSpaceQueryStore,spaceId,channelId)}>{messages.voice.joinWithCamera}</HubButton>}</div>}
    </footer>
  </section>;
}
