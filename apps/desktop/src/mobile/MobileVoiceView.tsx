import { memo, useEffect, type ReactNode } from "react";
import { HeadphoneOff, MicOff, MonitorPlay, UserPlus } from "lucide-react";
import { useNavigate } from "react-router";
import { buildSpaceChannelRoute, productRoutePaths,
  productLocationState } from "../app/router/routeDescriptors";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey,
  scopedVoiceParticipantsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { landingChannel } from "../features/scopedSpaces/spaceLanding";
import { scopedSpaceQueryStore,
  useScopedSpaceQuery } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants }
  from "../features/scopedSpaces/scopedVoiceParticipantsQuery";
import { joinScopedVoiceChannel } from "../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useScopedNaming } from "../features/scopedSpaces/useScopedNaming";
import { scopedAuthor } from "../features/scopedSpaces/scopedTimelineAdapter";
import { VOICE_STAGE_MAX_TILES } from "../features/scopedSpaces/voiceStageModel";
import type { ScopedVoiceParticipant } from "../bridge/scopedVoiceBridge";
import { CallJoinActions, useFocusAfterJoin } from "../features/calls/CallJoinActions";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import { MobileHeaderBack } from "./MobileHeaderBack";
import { MobileSpaceArt } from "./MobileSpaceArt";
import { useMobileSlot } from "../shared/theme/mobileKit";
import { useSwitcherItems } from "../app/shell/SwitcherHost";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import { MobileVoicePeer } from "./MobileVoicePeer";
import { streamers, useLiveKeys } from "../features/screenShare/streamersStore";
import { watchVoiceTile } from "../features/scopedSpaces/scopedScreenShareActions";
import "./MobileVoice.css";
const EMPTY: readonly ScopedVoiceParticipant[] = [];

const MobileVoiceCard = memo(function MobileVoiceCard({
  accountId, spaceId, channelId, person, name, streaming,
}: {
  accountId: string; spaceId: string; channelId: string;
  person: ScopedVoiceParticipant; name: string; streaming: boolean;
}) {
  const { messages } = useI18n();
  return <div className="mobile-voice-person" role="listitem">
    <div className="mobile-voice-avatar">
      <HubAvatar seed={person.accountId} name={name} size="xl" standalone={false} />
    </div>
    <strong dir="auto" data-user-text="">{name}</strong>
    {(person.muted || person.deafened) && <span className="mobile-voice-person-flags">
      {person.muted && <MicOff size={18} aria-label={messages.voice.muted} />}
      {person.deafened && <HeadphoneOff size={18} aria-label={messages.voice.deafened} />}
    </span>}
    {streaming && <HubIconButton label={messages.screenShare.watch} icon={<MonitorPlay />}
      onClick={() => watchVoiceTile(spaceId, channelId, person)} />}
    <MobileVoicePeer key={`${accountId}:${person.accountId}`} accountId={accountId}
      peerAccountId={person.accountId} name={name} className="mobile-voice-person-hit" />
  </div>;
});

/**
 * The phone's room: its preview and joins, then in the call `call` (the shared surface and its
 * chat) under the same header, with Invite while nobody else is here.
 */
export function MobileVoiceView({ accountId, spaceId, channelId, channelName, canStream, onInvite,
  call }: {
  accountId: string; spaceId: string; channelId: string; channelName: string; canStream: boolean;
  onInvite: (() => void) | null; call: ReactNode;
}) {
  const { messages } = useI18n();
  const copy = useMobileVoiceCopy();
  const navigate = useNavigate();
  const bound = useScopedVoiceStore(state => state.accountId === accountId);
  const pending = useScopedVoiceStore(state =>
    state.accountId === accountId ? state.pending : null);
  const allow = useScopedVoiceStore(state =>
    state.accountId === accountId ? state.allow : null);
  const joined = useScopedVoiceStore(state => state.accountId === accountId &&
    state.voice?.channel?.spaceId === spaceId && state.voice.channel.channelId === channelId);
  useFocusAfterJoin(joined, () =>
    document.querySelector<HTMLElement>("[data-call-strip] > .call-strip-summary"));
  const error = useScopedVoiceStore(state =>
    state.accountId === accountId ? state.errorCode : null);
  const entry = useScopedSpaceQuery(accountId, scopedVoiceParticipantsKey(spaceId, channelId));
  const participants = entry?.kind === "voiceParticipants" ? entry.participants : EMPTY;
  const naming = useScopedNaming(spaceId, participants);
  const liveStreams = useLiveKeys(spaceId, channelId);
  useEffect(() => {
    if (!bound) return;
    void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId);
    void streamers.fetch(spaceId, channelId);
  }, [accountId, spaceId, channelId, bound]);
  const loading = entry === null || entry.status === "loading", busy = !bound || pending !== null;
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = list?.kind === "spaceList" ? list.spaces : [];
  const switcher = useSwitcherItems({ accountId, spaces,
    listStatus: list?.status === "error" ? "error" : !list || list.status === "loading"
      ? "loading" : "ready" });
  const art = switcher.items.flatMap(item => item.kind === "space" ? [item] :
    item.kind === "group" ? item.children : []).find(item => item.spaceId === spaceId);
  const others = participants.filter(person => !person.isLocal);
  const crowd = others.length > VOICE_STAGE_MAX_TILES ? "list" : "cards";
  const VoiceStage = useMobileSlot("MobileVoiceStage");
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const back = () => {
    const text = channels?.kind === "channels" ? landingChannel(spaceId, channels.channels) : null;
    void navigate(text === null ? productRoutePaths.spaces : buildSpaceChannelRoute(spaceId, text),
      { state: text === null ? productLocationState(accountId) :
        { ...productLocationState(accountId), drawer: "left" } });
  };
  const join = (video = false) => void joinScopedVoiceChannel(
    scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId, undefined, undefined, video);
  const header = <>
    <MobileHeaderBack onBack={back} />
    <MobileHeaderPrimary><div data-mobile-voice-header="" className="mobile-voice-header">
      <strong dir="auto" data-user-text="">{channelName}</strong>
    </div></MobileHeaderPrimary>
  </>;
  if (joined) {
    const alone = entry?.status === "ready" &&
      participants.every(person => person.accountId === accountId);
    return <section className="mobile-voice-view" data-mobile-full-call-view="true">
      {header}
      {alone && onInvite && <div className="mobile-voice-invite-card">
        <UserPlus size={24} aria-hidden="true" /><p>{copy.aloneShort}</p>
        <HubButton variant="secondary" onClick={onInvite}>{copy.inviteShort}</HubButton>
      </div>}
      {call}
    </section>;
  }
  return <section className="mobile-voice-view" data-mobile-full-call-view="true"
    data-kit-stage={VoiceStage ? "" : undefined}>
    {VoiceStage && art && <div className="mobile-voice-stage-art" aria-hidden="true">
      <VoiceStage place={art.place} participants={others.length} />
    </div>}
    {header}
    <div className="mobile-voice-body">
      <header className="mobile-voice-summary">
        <div className="mobile-voice-summary-copy"><p>{copy.liveCall}</p>
          <h1 dir="auto" data-user-text={art?.name == null ? undefined : ""}>
            {art?.name ?? copy.voiceChannel}
          </h1>
          <div className="mobile-voice-summary-status"><span className="mobile-voice-status-dot" />
            <span>{pending === "join"
              ? allow === "microphone" ? messages.calls.allowMicrophone
                : allow === "camera" ? messages.calls.allowCamera : copy.connecting
              : copy.notJoined}</span>
          </div>
        </div>
        {art && <div className="mobile-voice-summary-art"><MobileSpaceArt item={art} /></div>}
        <div className="mobile-voice-section-heading"><h2>{copy.inCall}</h2>
          <span>{loading ? "\u2026" : others.length}</span>
        </div>
      </header>
      {loading && <div className="mobile-voice-tiles">
        {[0, 1, 2].map(key => <HubSkeleton key={key} shape="rect" />)}
      </div>}
      <div className="mobile-voice-tiles" role="list" aria-label={copy.participants}
        data-crowd={crowd}>
        {!loading && others.map(person => {
          const author = scopedAuthor(person.accountId, naming);
          return <MobileVoiceCard key={`${person.accountId}:${person.deviceId}`}
            accountId={accountId} spaceId={spaceId} channelId={channelId} person={person}
            name={author.kind === "id" ? copy.participant : author.name}
            streaming={liveStreams.has(`${person.accountId}:${person.deviceId}`)} />;
        })}
      </div>
      {entry?.status === "error" && <div className="mobile-voice-notice" role="alert">
        <p>{copy.participantsFailed}</p><HubButton variant="secondary" onClick={() =>
          void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId)}>
          {copy.retry}
        </HubButton>
      </div>}
      {error && <div role="alert"><p>{messages.scopedSpaces.errorMessage(error)}</p>
        <HubButton onClick={() => join()} disabled={busy}>{copy.retry}</HubButton>
      </div>}
    </div>
    <footer className="mobile-voice-footer">
      <CallJoinActions video={participants.some(person => person.video)} canStream={canStream}
        disabled={busy} onJoin={() => join()} onCamera={() => join(true)} />
    </footer>
  </section>;
}
