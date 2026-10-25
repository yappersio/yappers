import { useEffect, useState } from "react";
import { useStore } from "zustand";
import { Mic, MicOff, Headphones, HeadphoneOff, PhoneOff, Ban } from "lucide-react";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { useWorkspaceOpenProfile } from "./WorkspaceProfileContext";
import { ShareScreenIconButton } from "../../screenShare/ScreenSharePanelSection";
import type { WorkspaceSourceContentProps } from "./WorkspaceSourceContent";
import { SourceUnavailable } from "./WorkspaceSourceContent";
import { useWorkspaceScopedData } from "./useWorkspaceScopedData";
import { sourceAvailability } from "./sourceModel";
import { useI18n } from "../../../i18n/I18nProvider";
import { shortId } from "../../../shared/format/shortId";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { useVoiceChannelView, useVoiceSpeaking } from "../../scopedSpaces/ScopedVoiceStage";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import { joinScopedVoiceChannel, leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../../scopedSpaces/scopedVoiceActions";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../../scopedSpaces/scopedVoiceParticipantsQuery";
import { scopedVoiceParticipantsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { watchVoiceTile } from "../../scopedSpaces/scopedScreenShareActions";
import type { VoiceTileModel } from "../../scopedSpaces/voiceStageModel";
import { streamers, streamersKey, peerKey } from "../../screenShare/streamersStore";
import { watchController, watchStageShown } from "../../screenShare/watchController";
import { useWatchState } from "../../screenShare/useScreenShare";
import { StreamStage } from "../../screenShare/StreamStage";

export function WorkspaceVoiceContent(props: WorkspaceSourceContentProps) {
  const data = useWorkspaceScopedData(props.accountId, props.source);
  const availability = sourceAvailability(props.source, { contacts: props.contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  if (availability !== "ready") return <SourceUnavailable loading={availability === "loading"} />;
  return <VoiceBody accountId={props.accountId} spaceId={data.spaceId} channelId={data.channelId} canStream={data.capabilities.stream} />;
}

function VoiceBody({ accountId, spaceId, channelId, canStream }: { accountId: string; spaceId: string; channelId: string; canStream: boolean }) {
  const { messages, localeTag } = useI18n();
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  const [pageIndex, setPageIndex] = useState(0);
  const pageCount = Math.max(1, Math.ceil(view.tiles.length / 24));
  const page = Math.min(pageIndex, pageCount - 1);
  useEffect(() => scopedSpaceQueryStore.getState().retainWorkspace(accountId, scopedVoiceParticipantsKey(spaceId, channelId)), [accountId, spaceId, channelId]);
  if (view.status === "loading") return <SourceUnavailable loading />;
  if (view.status === "error") return <SourceUnavailable onRetry={() => void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId)} />;
  return <div className="workspace-voice"><ul className="workspace-voice-tiles" aria-label={messages.voice.participantsLabel(view.channel?.name ?? "")}>{view.tiles.slice(page * 24, (page + 1) * 24).map(tile => <VoiceParticipant key={tile.key} tile={tile} spaceId={spaceId} channelId={channelId} />)}</ul>
    {pageCount > 1 && <div className="workspace-voice-controls"><HubButton size="sm" disabled={page === 0} onClick={() => setPageIndex(page - 1)}>{localeTag.startsWith("tr") ? "Önceki" : "Previous"}</HubButton><HubButton size="sm" disabled={page + 1 >= pageCount} onClick={() => setPageIndex(page + 1)}>{localeTag.startsWith("tr") ? "Sonraki" : "Next"}</HubButton></div>}
    {view.joined && view.voice?.channel ? <div className="workspace-voice-controls">
      <HubIconButton size="sm" label={messages.voice.mute} pressed={view.voice.channel.muted} disabled={view.pending !== null} icon={view.voice.channel.muted ? <MicOff size={16} /> : <Mic size={16} />} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")} />
      <HubIconButton size="sm" label={messages.voice.deafen} pressed={view.voice.channel.deafened} disabled={view.pending !== null} icon={view.voice.channel.deafened ? <HeadphoneOff size={16} /> : <Headphones size={16} />} onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "deafen")} />
      {canStream && <ShareScreenIconButton part="workspace-share" canShare={view.pending === null} description={messages.screenShare.goLiveHere} />}
      <HubIconButton size="sm" label={messages.voice.leaveShort} disabled={view.pending !== null} icon={<PhoneOff size={16} />} onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)} />
    </div> : <HubButton disabled={view.pending !== null} busy={view.joining} onClick={() => void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId)}>{messages.voice.joinVoice}</HubButton>}
  </div>;
}
function VoiceParticipant({ tile, spaceId, channelId }: { tile: VoiceTileModel; spaceId: string; channelId: string }) {
  const { messages, localeTag } = useI18n();
  const openProfile = useWorkspaceOpenProfile();
  const speaking = useVoiceSpeaking(spaceId, channelId, tile.key) && tile.baseState === "listening";
  const stateLabel = tile.blocked ? (localeTag.startsWith("tr") ? "Engellendi" : "Blocked") : tile.deafened ? messages.voice.deafened : tile.muted ? messages.voice.muted : speaking ? messages.voice.speaking : "";
  return <li className={`workspace-voice-person${speaking ? " is-speaking" : ""}`}><button type="button" className="workspace-voice-person-trigger" aria-label={[tile.name, stateLabel].filter(Boolean).join(" · ")} onClick={event => openProfile?.(tile.accountId, event.currentTarget)}><span className="workspace-voice-avatar"><HubAvatar seed={tile.accountId} name={tile.name} size="md" /></span><span className="workspace-voice-person-name" title={tile.name}>{tile.name}</span>{tile.blocked ? <Ban size={12} aria-hidden="true" /> : tile.deafened ? <HeadphoneOff size={12} aria-hidden="true" /> : tile.muted ? <MicOff size={12} aria-hidden="true" /> : null}</button>{tile.live && !tile.blocked && <HubButton size="sm" onClick={() => void watchVoiceTile(spaceId, channelId, tile)}>{localeTag.startsWith("tr") ? "İzle" : "Watch"}</HubButton>}</li>;
}

export function WorkspaceShareContent(props: WorkspaceSourceContentProps) {
  const data = useWorkspaceScopedData(props.accountId, props.source);
  const availability = sourceAvailability(props.source, { contacts: props.contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  if (availability !== "ready") return <SourceUnavailable loading={availability === "loading"} />;
  return <ShareBody {...props} spaceId={data.spaceId} channelId={data.channelId} />;
}
function ShareBody({ source, contacts, spaceId, channelId }: WorkspaceSourceContentProps & { spaceId: string; channelId: string }) {
  const { localeTag } = useI18n(), tr = localeTag.startsWith("tr");
  const entry = useStore(streamers.store, state => state.entries[streamersKey(spaceId, channelId)]);
  const watch = useWatchState();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { void streamers.fetch(spaceId, channelId); }, [spaceId, channelId]);
  const peers = entry?.streamers ?? [];
  const selected = source.kind === "share" ? source.streamId : undefined;
  const watched = watch.sharer ?? watch.ended?.sharer;
  const matches = watched !== undefined && watched !== null && (selected ? peerKey(watched) === selected : peers.some(peer => peerKey(peer) === peerKey(watched)));
  if (matches && watchStageShown(watch)) return <StreamStage name={contacts.find(contact => contact.accountId === watched.accountId)?.profile?.displayName ?? shortId(watched.accountId)} />;
  if (entry === undefined || entry.status === "loading") return <SourceUnavailable loading />;
  if (entry.status === "error" && peers.length === 0) return <SourceUnavailable onRetry={() => void streamers.fetch(spaceId, channelId)} />;
  const choices = selected ? peers.filter(peer => peerKey(peer) === selected) : peers;
  return <div className="workspace-voice">{error && <p role="alert">{error}</p>}{choices.length === 0 ? <p role="status">{selected ? (tr ? "Ekran paylaşımı sona erdi." : "Screen share ended.") : (tr ? "Şu anda ekran paylaşan yok." : "No one is sharing their screen.")}</p> : choices.map(peer => <HubButton key={peerKey(peer)} onClick={() => { setError(null); void watchController.watch(peer).then(result => { if (!result.ok && result.reason !== "cancelled") setError(tr ? "Paylaşım açılamadı. Görüşmeye katılıp yeniden dene." : "Could not open the share. Join the call and try again."); }); }}>{contacts.find(contact => contact.accountId === peer.accountId)?.profile?.displayName ?? shortId(peer.accountId)} · {tr ? "İzle" : "Watch"}</HubButton>)}</div>;
}
