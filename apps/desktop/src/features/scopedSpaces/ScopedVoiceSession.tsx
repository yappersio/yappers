import { anatomyProps } from "../../shared/ui/anatomy";
import { ShieldCheck, TriangleAlert } from "lucide-react";
import { memo, useId, useMemo } from "react";

import type { ScopedVoiceDevice } from "../../bridge/scopedVoiceBridge";
import { ContextSlot } from "../../app/shell/RegionSlots";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
import type { VoiceContextMode } from "../../shared/theme/themePack";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { ParticipantLiveBadge } from "../screenShare/ParticipantLiveBadge";

import { ScopedVoiceBlockedTag } from "./ScopedBlockedNotice";
import { VoiceLocalMuteFlag, useVoiceParticipantMenu } from "./ScopedVoiceParticipantMenu";
import { ScopedVoiceSettings } from "./ScopedVoiceSettings";
import { useVoiceChannelView, useVoiceSpeaking } from "./ScopedVoiceStage";
import { useVoiceExperience, voicePathLabel } from "./ScopedVoiceTile";
import { watchVoiceTile } from "./scopedScreenShareActions";
import { useScopedVoiceStore } from "./scopedVoiceStore";
import { voiceDeviceCode, voiceLinkMap, type VoiceTileModel } from "./voiceStageModel";

/**
 * What the context column shows beside the voice stage in the applied
 * experience (`ThemePack.voiceContext`): the voice session, the Space's own
 * column, or nothing. The route mounts `ScopedVoiceSession` only for
 * `"session"`.
 */
export function useVoiceContextMode(): VoiceContextMode {
  return getThemePack(useVoiceExperience()).voiceContext ?? "session";
}

/**
 * The voice session in the context column (design-system 10.3, C): while
 * this device is in the channel, the pack's `LinkMap` of this device ("You")
 * and the other participants with their real paths (an edge only where a
 * voice link exists, live only once it connected); the other participants
 * (name, path, the measured round trip where presence has one, since when);
 * the relay notice when any link is relayed; and this device's audio, as
 * controls and as the summary some dialects print. The route mounts it
 * while the voice stage shows, the experience asks for it
 * (`useVoiceContextMode`) and no other side panel is open; it fills the
 * context slot itself. Memoized: it renders again only when its props change.
 */
export const ScopedVoiceSession = memo(function ScopedVoiceSession({
  accountId,
  spaceId,
  channelId,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.voice;
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  const LinkMap = useDecor("LinkMap");
  const Texture = useDecor("Texture");
  // The relay note's wording: Aperture's concept, or Relay's (every other session).
  const noteLook = useVoiceExperience() === "lens" ? "lens" : "relay";
  const connectionId = useId();
  const audioId = useId();
  const deviceId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.deviceId
      : null,
  );
  const devices = useScopedVoiceStore((state) => state.devices);
  const map = useMemo(
    () => voiceLinkMap(view.tiles, text.you, text.rttShort),
    [view.tiles, text.you, text.rttShort],
  );
  const peers = useMemo(() => view.tiles.filter((tile) => !tile.isLocal), [view.tiles]);
  const relayed = peers.filter((tile) => tile.path === "relayed");
  const linked = view.tiles.filter(
    (tile) => tile.isLocal || tile.path === "direct" || tile.path === "relayed",
  ).length;
  const joinedAt = useMemo(() => {
    const time = new Intl.DateTimeFormat(localeTag, { hour: "2-digit", minute: "2-digit" });
    const dated = new Intl.DateTimeFormat(localeTag, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
    // The time alone for today; an earlier day names its date too.
    return (sinceMs: number) => {
      const since = new Date(sinceMs);
      const today = new Date().toDateString() === since.toDateString();
      return text.joinedAt((today ? time : dated).format(since));
    };
  }, [localeTag, text]);

  function deviceName(list: readonly ScopedVoiceDevice[] | undefined, id: string | null): string {
    if (id === null) return text.systemDefault;
    const device = list?.find((candidate) => candidate.deviceId === id);
    if (device === undefined) return text.unavailableDevice;
    return device.name.trim().length > 0 ? device.name : text.unnamedDevice;
  }

  return (
    <ContextSlot title={text.sessionTitle}>
      <div data-scope="voice-session" data-part="root" data-joined={view.joined ? "" : undefined} className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-root">
        <header data-scope="voice-session" data-part="header" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-header">
          <p data-scope="voice-session" data-part="kicker" aria-hidden="true" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-kicker">
            <span>{text.kickerVoice}</span>
            <span data-scope="voice-session" data-part="kicker-sep" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-kicker-sep" />
            <span lang={userTextLang(view.channel?.name ?? "")}>{view.channel?.name}</span>
          </p>
          <h2 data-scope="voice-session" data-part="title" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-title">
            <span data-scope="voice-session" data-part="title-session" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-title-session">
              {text.sessionTitle}
            </span>
            <span data-scope="voice-session" data-part="title-links" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-title-links">
              {text.linksTitle}
            </span>
          </h2>
          <span data-scope="voice-session" data-part="count" data-numeric="" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-count">
            <span data-scope="voice-session" data-part="count-people" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-count-people">
              {text.sessionPeople(view.tiles.length)}
            </span>
            <span data-scope="voice-session" data-part="count-connected" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-count-connected">
              <b>{text.connectedOf(linked, view.tiles.length)}</b>
              {text.connectedWord}
            </span>
          </span>
        </header>
        {view.joined && view.tiles.length > 0 && (
          <div data-scope="voice-session" data-part="map" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-map">
            <LinkMap nodes={map.nodes} edges={map.edges} focusId={map.nodes[0]?.id} />
          </div>
        )}
        <section data-scope="voice-session" data-part="connection" aria-labelledby={connectionId} className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-connection">
          <h3 id={connectionId} data-scope="voice-session" data-part="heading" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading">
            <span data-scope="voice-session" data-part="heading-connection" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading-connection">
              {text.connectionHeading}
            </span>
            <span data-scope="voice-session" data-part="heading-peers" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading-peers">
              {text.perPeerHeading}
            </span>
            <span data-scope="voice-session" data-part="heading-count" data-numeric="" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading-count">
              {String(peers.length).padStart(2, "0")}
            </span>
          </h3>
          <ul data-scope="voice-session" data-part="peers" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peers">
            {peers.map((tile) => (
              <VoiceSessionPeer
                key={tile.key}
                tile={tile}
                spaceId={spaceId}
                channelId={channelId}
                joinedAt={joinedAt(tile.sinceMs)}
              />
            ))}
          </ul>
          {view.joined && relayed.length > 0 && (
            <HubCallout
              data-voice-part="session-relay"
              tone="warning"
              icon={<TriangleAlert size={16} />}
              title={text.relayNoticeTitle}
            >
              <b data-scope="voice-session" data-part="relay-lead" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-relay-lead">
                {text.sessionRelayLead(
                  relayed.map((tile) => tile.firstName),
                  localeTag,
                  noteLook,
                )}
              </b>{" "}
              {text.sessionRelayBody(noteLook)}
            </HubCallout>
          )}
        </section>
        <section data-scope="voice-session" data-part="audio" aria-labelledby={audioId} className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio">
          <h3 id={audioId} data-scope="voice-session" data-part="heading" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading">
            <span data-scope="voice-session" data-part="heading-audio" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading-audio">
              {text.audioHeading}
            </span>
            <span data-scope="voice-session" data-part="heading-your-audio" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-heading-your-audio">
              {text.yourAudioHeading}
            </span>
          </h3>
          <dl data-scope="voice-session" data-part="audio-summary" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio-summary">
            <div data-scope="voice-session" data-part="audio-row" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio-row">
              <dt>{text.inputDevice}</dt>
              <dd>{deviceName(devices?.inputs, view.voice?.inputDeviceId ?? null)}</dd>
            </div>
            <div data-scope="voice-session" data-part="audio-row" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio-row">
              <dt>{text.outputDevice}</dt>
              <dd>{deviceName(devices?.outputs, view.voice?.outputDeviceId ?? null)}</dd>
            </div>
            <div data-scope="voice-session" data-part="audio-row" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio-row">
              <dt>{text.inputMode}</dt>
              <dd>{view.voice?.pushToTalk === true ? text.pushToTalk : text.voiceActivity}</dd>
            </div>
          </dl>
          <div data-scope="voice-session" data-part="audio-controls" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-audio-controls">
            <ScopedVoiceSettings />
          </div>
        </section>
        <footer data-scope="voice-session" data-part="footer" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-footer">
          <span data-scope="voice-session" data-part="footer-sealed" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-footer-sealed">
            <ShieldCheck size={14} aria-hidden="true" />
            {text.sealedRelays}
          </span>
          {deviceId !== null && (
            <span data-scope="voice-session" data-part="footer-node" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-footer-node">
              <span data-numeric="">{text.nodeLabel(voiceDeviceCode(deviceId))}</span>
              <Texture kind="barcode" seed={`node-${deviceId}`} width={64} height={14} />
            </span>
          )}
        </footer>
      </div>
    </ContextSlot>
  );
});

const VoiceSessionPeer = memo(function VoiceSessionPeer({
  tile,
  spaceId,
  channelId,
  joinedAt,
}: {
  tile: VoiceTileModel;
  spaceId: string;
  channelId: string;
  joinedAt: string;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const speaking = useVoiceSpeaking(spaceId, channelId, tile.key);
  const path = voicePathLabel(tile, text);
  const menu = useVoiceParticipantMenu({
    accountId: tile.accountId,
    name: tile.name,
    isLocal: tile.isLocal,
    spaceId,
  });
  return (
    <li
      {...anatomyProps("li", {
"data-scope": "voice-session",
"data-part": "peer",
"data-path": tile.path,
"data-speaking": speaking ? "" : undefined,
...(menu.targetProps)
})}
    >
      <HubAvatar
        seed={tile.accountId}
        name={tile.name}
        size="lg"
        speaking={speaking}
        standalone={false}
      />
      <span data-scope="voice-session" data-part="peer-name" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-name">
        <span data-truncate="" lang={userTextLang(tile.name)}>
          {tile.name}
        </span>
        {tile.blocked && <ScopedVoiceBlockedTag />}
        <VoiceLocalMuteFlag accountId={tile.accountId} scope="voice-session" />
        {tile.live && (
          <ParticipantLiveBadge
            accountId={tile.accountId}
            deviceId={tile.deviceId}
            name={tile.name}
            own={tile.isLocal}
            blocked={tile.blocked}
            size="sm"
            onWatch={() => watchVoiceTile(spaceId, channelId, tile)}
          />
        )}
      </span>
      <span data-scope="voice-session" data-part="peer-path" data-path={tile.path} data-numeric="" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-path">
        {tile.path === "relayed" && <TriangleAlert size={12} aria-hidden="true" />}
        {path}
      </span>
      <span
        data-scope="voice-session"
        data-part="peer-kind"
        data-path={tile.path}
        aria-hidden="true" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-kind"
      >
        {tile.path === "relayed" && <TriangleAlert size={12} />}
        {tile.path === "relayed"
          ? text.pathRelayShort
          : tile.path === "direct"
            ? text.pathDirect
            : path}
      </span>
      {tile.rttMs !== null && (
        <span data-scope="voice-session" data-part="peer-latency" aria-hidden="true" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-latency">
          <span data-scope="voice-session" data-part="peer-latency-key" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-latency-key">
            {text.latencyKey}
          </span>
          <b data-numeric="">{text.rttShort(tile.rttMs)}</b>
        </span>
      )}
      <span data-scope="voice-session" data-part="peer-since" data-numeric="" className="hub-has-scope hub-scope-voice-session hub-has-part hub-part-peer-since">
        {joinedAt}
      </span>
      {menu.layer}
    </li>
  );
});
