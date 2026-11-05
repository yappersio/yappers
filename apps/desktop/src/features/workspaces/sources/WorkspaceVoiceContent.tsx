import { useEffect, useState, type CSSProperties } from "react";
import { useStore } from "zustand";
import { Mic, MicOff, Headphones, HeadphoneOff, PhoneOff } from "lucide-react";
import { ShareScreenIconButton } from "../../calls/ScreenSharePanelSection";
import type { WorkspaceSourceContentProps } from "./WorkspaceSourceContent";
import { SourceUnavailable } from "./WorkspaceSourceContent";
import { useWorkspaceScopedData } from "./useWorkspaceScopedData";
import { sourceAvailability } from "./sourceModel";
import { useI18n } from "../../../i18n/I18nProvider";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { sharerName } from "./sharerName";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { ConnectedVoiceListRow, ConnectedVoiceTile, useVoiceChannelView } from "../../scopedSpaces/ScopedVoiceStage";
import { scopedVoiceStore, useScopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import { joinScopedVoiceChannel, leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../../scopedSpaces/scopedVoiceActions";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../../scopedSpaces/scopedVoiceParticipantsQuery";
import { scopedVoiceParticipantsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { VOICE_STAGE_ROW, voiceStageCrowd } from "../../scopedSpaces/voiceStageModel";
import { streamers, streamersKey, peerKey } from "../../screenShare/streamersStore";
import { watchStageShown } from "../../screenShare/watchController";
import type { StreamPeer } from "../../../bridge/screenShareBridge";
import { callMediaRuntime } from "../../calls/callMediaRuntime";
import { useCallMediaStage } from "../../calls/useCallMedia";
import { callRequestKey } from "../../calls/activeCallOwner";
import { useWatchState } from "../../screenShare/useScreenShare";
import { StreamStage } from "../../calls/StreamStage";

export function WorkspaceVoiceContent(props: WorkspaceSourceContentProps) {
  const data = useWorkspaceScopedData(props.accountId, props.source);
  const availability = sourceAvailability(props.source, { contacts: props.contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  if (availability !== "ready") return <SourceUnavailable loading={availability === "loading"} />;
  return <VoiceBody accountId={props.accountId} spaceId={data.spaceId} channelId={data.channelId} canStream={data.capabilities.stream} />;
}

/**
 * The voice room in a window: the voice stage's own participant cards (every look's tile, empty chip
 * and "here before joining" line), in the stage's crowd steps (cards, then the compact list), at the
 * Workspace's compact pitch (`workspaces.css`), with the call controls at the foot.
 */
function VoiceBody({ accountId, spaceId, channelId, canStream }: { accountId: string; spaceId: string; channelId: string; canStream: boolean }) {
  const { messages } = useI18n();
  const text = messages.voice;
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  useEffect(() => scopedSpaceQueryStore.getState().retainWorkspace(accountId, scopedVoiceParticipantsKey(spaceId, channelId)), [accountId, spaceId, channelId]);
  if (view.status === "loading") return <SourceUnavailable loading />;
  if (view.status === "error") return <SourceUnavailable onRetry={() => void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId)} />;
  const crowd = voiceStageCrowd(view.tiles.length);
  const label = text.participantsLabel(view.channel?.name ?? "");
  const style = { "--voice-row": Math.max(1, Math.min(view.tiles.length, VOICE_STAGE_ROW)) } as CSSProperties;
  return <div className="workspace-voice" data-crowd={crowd} style={style}>
    <p className="workspace-voice-meta" data-truncate="">{crowd === "empty" ? text.emptyTitle : view.joined ? text.stageMeta(view.counts.connected) : text.stageMetaHere(view.counts.connected)}</p>
    {crowd === "list" ? <ul data-scope="voice-stage" data-part="list" aria-label={label} className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-list">
      {view.tiles.map(tile => <ConnectedVoiceListRow key={tile.key} tile={tile} spaceId={spaceId} channelId={channelId} />)}
    </ul> : crowd !== "empty" && <ul data-scope="voice-stage" data-part="tiles" aria-label={label} className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-tiles">
      {view.tiles.map(tile => <ConnectedVoiceTile key={tile.key} tile={tile} spaceId={spaceId} channelId={channelId} />)}
    </ul>}
    {view.joined && view.voice?.channel ? <div className="workspace-voice-controls">
      <HubIconButton size="sm" label={text.mute} pressed={view.voice.channel.muted} disabled={view.pending !== null} icon={view.voice.channel.muted ? <MicOff size={16} /> : <Mic size={16} />} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")} />
      <HubIconButton size="sm" label={text.deafen} pressed={view.voice.channel.deafened} disabled={view.pending !== null} icon={view.voice.channel.deafened ? <HeadphoneOff size={16} /> : <Headphones size={16} />} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "deafen")} />
      {canStream && <ShareScreenIconButton part="workspace-share" canShare={view.pending === null} description={messages.screenShare.goLiveHere} />}
      <HubIconButton size="sm" label={text.leaveShort} disabled={view.pending !== null} icon={<PhoneOff size={16} />} onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)} />
    </div> : <HubButton disabled={view.pending !== null} busy={view.joining} onClick={() => void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId)}>{text.joinVoice}</HubButton>}
  </div>;
}

export function WorkspaceShareContent(props: WorkspaceSourceContentProps) {
  const data = useWorkspaceScopedData(props.accountId, props.source);
  const availability = sourceAvailability(props.source, { contacts: props.contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  if (availability !== "ready") return <SourceUnavailable loading={availability === "loading"} />;
  return <ShareBody {...props} spaceId={data.spaceId} channelId={data.channelId} />;
}
function ShareBody({ accountId, source, contacts, spaceId, channelId }: WorkspaceSourceContentProps & { spaceId: string; channelId: string }) {
  const { localeTag, messages } = useI18n(), tr = localeTag.startsWith("tr");
  const localName = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.profile?.displayName ?? null : null);
  const nameOf = (peerAccountId: string) => sharerName(peerAccountId, { spaceId, channelId },
    { accountId, name: localName, youLabel: messages.scopedSpaces.authorYou }, contacts);
  const call = useScopedVoiceStore(state => state.voice?.channel);
  const [request, setRequest] = useState<StreamPeer | null>(null);
  const entry = useStore(streamers.store, state => state.entries[streamersKey(spaceId, channelId)]);
  const watch = useWatchState();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { void streamers.fetch(spaceId, channelId); }, [spaceId, channelId]);
  const peers = entry?.streamers ?? [];
  const selected = source.kind === "share" ? source.streamId : undefined;
  const watched = watch.sharer ?? watch.ended?.sharer;
  const matches = watched !== undefined && watched !== null && (selected ? peerKey(watched) === selected : peers.some(peer => peerKey(peer) === peerKey(watched)));
  // The call's media owns the watch; this window holds the call's stage while it asks or shows.
  const inCall = call?.spaceId === spaceId && call.channelId === channelId;
  useCallMediaStage(inCall ? callRequestKey(accountId, call) : null,
    request !== null || (matches && watchStageShown(watch)));
  useEffect(() => {
    if (request === null) return;
    // A later Watch replaces this one; only the latest answer speaks.
    let latest = true;
    void callMediaRuntime.watchScreen(request).then(ok => {
      if (!latest) return;
      setRequest(null);
      if (!ok) {
        setError(tr ? "Paylaşım açılamadı. Görüşmeye katılıp yeniden dene."
          : "Could not open the share. Join the call and try again.");
      }
    });
    return () => { latest = false; };
  }, [request]);
  if (matches && watchStageShown(watch)) return <StreamStage name={nameOf(watched.accountId)} />;
  if (entry === undefined || entry.status === "loading") return <SourceUnavailable loading />;
  if (entry.status === "error" && peers.length === 0) return <SourceUnavailable onRetry={() => void streamers.fetch(spaceId, channelId)} />;
  const choices = selected ? peers.filter(peer => peerKey(peer) === selected) : peers;
  return <div className="workspace-voice">{error && <p role="alert">{error}</p>}{choices.length === 0 ? <p role="status">{selected ? (tr ? "Ekran paylaşımı sona erdi." : "Screen share ended.") : (tr ? "Şu anda ekran paylaşan yok." : "No one is sharing their screen.")}</p> : choices.map(peer => <HubButton key={peerKey(peer)} onClick={() => { setError(null); setRequest(peer); }}>{nameOf(peer.accountId)} · {tr ? "İzle" : "Watch"}</HubButton>)}</div>;
}
