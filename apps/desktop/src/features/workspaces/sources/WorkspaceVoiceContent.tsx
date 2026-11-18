import { memo, useEffect, useLayoutEffect, useState, type CSSProperties } from "react";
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
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { ConnectedVoiceListRow, ConnectedVoiceTile, useVoiceChannelView, useVoiceSpeaking } from "../../scopedSpaces/ScopedVoiceStage";
import { scopedVoiceStore, useScopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import { joinScopedVoiceChannel, leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../../scopedSpaces/scopedVoiceActions";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { fetchScopedVoiceParticipants } from "../../scopedSpaces/scopedVoiceParticipantsQuery";
import { scopedVoiceParticipantsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { VOICE_STAGE_ROW, voiceStageCrowd, type VoiceTileModel } from "../../scopedSpaces/voiceStageModel";
import { streamers, streamersKey, peerKey } from "../../screenShare/streamersStore";
import type { StreamPeer } from "../../../bridge/screenShareBridge";
import { useActiveCallOwner, useCallMedia } from "../../calls/useCallMedia";
import { mediaKey, mediaRegistry } from "../../screenShare/watchController";
import { useMediaEntryState } from "../../screenShare/useScreenShare";
import { WatchedScreenStage } from "../../calls/StreamStage";
import { showCanvasCallPanel } from "../state/canvasCallPanel";

export function WorkspaceVoiceContent(props: WorkspaceSourceContentProps) {
  const data = useWorkspaceScopedData(props.accountId, props.source);
  const availability = sourceAvailability(props.source, { contacts: props.contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  if (availability !== "ready") return <SourceUnavailable loading={availability === "loading"} />;
  return <VoiceBody accountId={props.accountId} spaceId={data.spaceId} channelId={data.channelId} canStream={data.capabilities.stream} />;
}

/** Below this window size (px) the room is one row of faces, never crushed cards (0.0.1 test #30). */
const COMPACT_VOICE = { width: 360, height: 300 };

/** Whether `node`'s box is under the compact size, measured as it resizes. */
function useCompactBox(node: HTMLElement | null): boolean {
  const [compact, setCompact] = useState(false);
  useLayoutEffect(() => {
    if (node === null) return undefined;
    const observer = new ResizeObserver(([entry]) => {
      const { inlineSize, blockSize } = entry.contentBoxSize[0];
      setCompact(inlineSize < COMPACT_VOICE.width || blockSize < COMPACT_VOICE.height);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [node]);
  return compact;
}

/** One face in the compact row: the avatar with its speaking ring, the name on hover. */
const CompactVoiceFace = memo(function CompactVoiceFace({ tile, spaceId, channelId }: {
  tile: VoiceTileModel; spaceId: string; channelId: string;
}) {
  const speaking = useVoiceSpeaking(spaceId, channelId, tile.key);
  return <li className="workspace-voice-face" data-state={tile.deafened ? "deafened" : tile.muted ? "muted" : undefined}>
    <HubTooltip content={tile.name} revealOnPress>
      <span tabIndex={0} aria-label={tile.name}>
        <HubAvatar seed={tile.accountId} name={tile.name} size="lg" speaking={speaking} standalone={false} />
      </span>
    </HubTooltip>
  </li>;
});

/**
 * The voice room in a window: the voice stage's own participant cards (every look's tile, empty chip
 * and "here before joining" line), in the stage's crowd steps (cards, then the compact list), at the
 * Canvas's compact pitch (`workspaces.css`), with the call controls at the foot. A small window
 * shows one row of faces instead, and an empty room centres its line and Join.
 */
function VoiceBody({ accountId, spaceId, channelId, canStream }: { accountId: string; spaceId: string; channelId: string; canStream: boolean }) {
  const { messages } = useI18n();
  const text = messages.voice;
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const compact = useCompactBox(root);
  useEffect(() => scopedSpaceQueryStore.getState().retainWorkspace(accountId, scopedVoiceParticipantsKey(spaceId, channelId)), [accountId, spaceId, channelId]);
  if (view.status === "loading") return <SourceUnavailable loading />;
  if (view.status === "error") return <SourceUnavailable onRetry={() => void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId)} />;
  const stageCrowd = voiceStageCrowd(view.tiles.length);
  const crowd = compact && stageCrowd !== "empty" ? "compact" : stageCrowd;
  const label = text.participantsLabel(view.channel?.name ?? "");
  const style = { "--voice-row": Math.max(1, Math.min(view.tiles.length, VOICE_STAGE_ROW)) } as CSSProperties;
  return <div ref={setRoot} className="workspace-voice" data-crowd={crowd} style={style}>
    <p className="workspace-voice-meta" data-truncate="">{crowd === "empty" ? text.emptyTitle : view.joined ? text.stageMeta(view.counts.connected) : text.stageMetaHere(view.counts.connected)}</p>
    {crowd === "compact" ? <ul className="workspace-voice-faces" aria-label={label}>
      {view.tiles.map(tile => <CompactVoiceFace key={tile.key} tile={tile} spaceId={spaceId} channelId={channelId} />)}
    </ul> : crowd === "list" ? <ul data-scope="voice-stage" data-part="list" aria-label={label} className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-list">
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
  const owner = useActiveCallOwner();
  const inCall = call?.spaceId === spaceId && call.channelId === channelId;
  const inThisCall = owner?.kind === "scoped" && owner.channel.spaceId === spaceId &&
    owner.channel.channelId === channelId;
  const [request, setRequest] = useState<StreamPeer | null>(null);
  const entry = useStore(streamers.store, state => state.entries[streamersKey(spaceId, channelId)]);
  const media = useCallMedia();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { void streamers.fetch(spaceId, channelId); }, [spaceId, channelId]);
  const peers = entry?.streamers ?? [];
  const selected = source.kind === "share" ? source.streamId : undefined;
  const requestState = useMediaEntryState(request ?? { accountId: "", deviceId: "" }, "screen");
  useEffect(() => {
    if (request === null) return undefined;
    const key = mediaKey(request, "screen");
    void mediaRegistry.want(key, { encoding: 0, maxTemporal: 1, maxHeight: 720 }).then(result => {
      if (!result.ok && result.reason === "backend") setError(messages.screenShare.watchFailure(result.code));
    }).catch(() => undefined);
    return () => { if (!inCall) void mediaRegistry.want(key, null); };
  }, [request, inCall, messages]);
  const callWatched = media.watchedScreen === null ? null : (() => {
    const parts = media.watchedScreen.split(":");
    return parts.length < 3 ? null : { accountId: parts[0]!, deviceId: parts[1]! };
  })();
  const matches = (peer: StreamPeer | null) => peer !== null &&
    (selected ? peerKey(peer) === selected : peers.some(candidate => peerKey(candidate) === peerKey(peer)));
  if (entry === undefined || entry.status === "loading") return <SourceUnavailable loading />;
  if (entry.status === "error" && peers.length === 0) return <SourceUnavailable onRetry={() => void streamers.fetch(spaceId, channelId)} />;
  if (inThisCall && matches(callWatched)) {
    // The call panel is the one persistent host for the call's picture (#189). A share window on
    // the same Canvas must not take the watched canvas from it, visible or hidden.
    return <div className="workspace-voice">
      <p role="status">{messages.screenShare.watchingInCall}</p>
      <HubButton size="sm" onClick={() => { showCanvasCallPanel(); }}>{messages.calls.showCall}</HubButton>
    </div>;
  }
  const watchedPeer = callWatched ?? (requestState.phase !== "idle" ? request : null);
  if (watchedPeer !== null && matches(watchedPeer)) {
    return <div className="workspace-voice">
      <WatchedScreenStage peer={watchedPeer} name={nameOf(watchedPeer.accountId)}
        onStopWatching={() => {
          setRequest(null);
          void mediaRegistry.want(mediaKey(watchedPeer, "screen"), null);
        }} />
    </div>;
  }
  const choices = selected ? peers.filter(peer => peerKey(peer) === selected) : peers;
  return <div className="workspace-voice">{error && <p role="alert">{error}</p>}{choices.length === 0 ? <p role="status">{selected ? (tr ? "Ekran paylaşımı sona erdi." : "Screen share ended.") : (tr ? "Şu anda ekran paylaşan yok." : "No one is sharing their screen.")}</p> : choices.map(peer => <HubButton key={peerKey(peer)} onClick={() => { setError(null); setRequest(peer); }}>{nameOf(peer.accountId)} · {tr ? "İzle" : "Watch"}</HubButton>)}</div>;
}
