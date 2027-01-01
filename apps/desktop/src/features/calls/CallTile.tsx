// One tile of the call stage (M6; design 4.12): a camera or a screen, remote or this device's,
// in every state of the design's table. The component is presentational apart from the live
// canvas it takes from the registry and this device's own preview; the stage decides the layout.
//
// A remote picture's canvas is the registry's kept element for its media key, so a tile that moves
// between the grid, the focus slot, a page and another host never re-attaches the stream (#189).
// A drawn tile holds its subscription's stage (`holdStage`), whatever its state: the registry asks
// the sharer to stop sending video once no stage held it for ten seconds, and to send it again
// when one does. An off-page tile is kept for the page count only and holds nothing.
// The name and marks sit on the tile's own scrim, never on the raw video or backdrop. A screen
// opens on its own, so its tile is the picture with Watch only enlarging it; a second live screen
// is a Switch card, and a share this device stopped is a card with Watch. The card's gentle pulse
// is opacity only and stops once the share was opened once.

import { Eye, Maximize2, Minimize2, Pause, ScreenShare, VideoOff, BarChart3 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { screenPublisher } from "../screenShare/publishers";
import { ShareLocalPreview } from "../screenShare/ShareLocalPreview";
import { StreamVolumeControl } from "../screenShare/StreamVolume";
import { knownContactProfile } from "../people/knownContactProfiles";
import { useKnownMemberNames } from "../people/personName";
import { useStreamControl } from "../screenShare/StreamControl";
import { useStreamDraw } from "../screenShare/StreamDraw";
import { mediaRegistry } from "../screenShare/watchController";
import { useMediaStats, useShareState } from "../screenShare/useScreenShare";
import { callMediaRuntime } from "./callMediaRuntime";
import type { CallTile } from "./callStageModel";
import { pressOnTileBar, stageHoldKey, tileFlipKey } from "./callStageModel";
import { SelfCameraControls, SelfCameraPicture } from "./CameraViews";
import { useFullscreenStage } from "./StreamStage";

/** The screens this device has opened once: a reopened Watch card no longer pulses. */
const opened = new Set<string>();

/**
 * The canvas of a subscription, kept by the registry. The element is made once per watch and
 * moved between hosts; a restarted worker swaps in a new one (`canvasVersion`).
 */
function MediaPicture({ mediaKey, session, canvasVersion }: {
  mediaKey: string; session: number; canvasVersion: number;
}) {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const node = host.current;
    if (node === null) return undefined;
    const canvas = mediaRegistry.canvasOf(mediaKey);
    if (canvas !== null) {
      if (canvas.parentElement !== node) node.append(canvas);
      return () => {
        if (canvas.parentElement === node) canvas.remove();
      };
    }
    // The registry makes the canvas when the watch starts; follow it until it exists.
    const stop = mediaRegistry.subscribe(() => {
      const next = mediaRegistry.canvasOf(mediaKey);
      if (next !== null && next.parentElement !== node) node.append(next);
    });
    return () => {
      stop();
      const held = node.firstElementChild;
      if (held !== null) held.remove();
    };
  }, [mediaKey, session, canvasVersion]);
  return <div ref={host} className="call-tile-canvas" data-part="canvas-host" />;
}

/** The picture of a live camera or a watched screen. */
function RemotePicture({ tile }: { tile: CallTile }) {
  if (tile.key === null) return null;
  return <MediaPicture mediaKey={tile.key} session={tile.session}
    canvasVersion={tile.canvasVersion} />;
}

/** The name and state marks of a tile, on the tile's own scrim. */
function TileLabel({ tile, name }: { tile: CallTile; name: string }) {
  const text = useI18n().messages.voice;
  const paused = tile.state === "paused";
  const cannot = tile.state === "cannot-play";
  return (
    <span className="call-tile-label" data-part="label">
      <HubTooltip kind="truncation" content={name}>
        <span className="call-tile-name" data-truncate="" data-user-text="">{name}</span>
      </HubTooltip>
      {paused && (
        <HubTooltip content={text.screenPaused}>
          <span className="call-tile-mark" data-mark="paused" role="img"
            aria-label={text.screenPaused}>
            <Pause size={14} aria-hidden="true" />
          </span>
        </HubTooltip>
      )}
      {cannot && (
        <HubTooltip content={text.cannotPlay}>
          <span className="call-tile-mark" data-mark="cannot-play" role="img"
            aria-label={text.cannotPlay}>
            <VideoOff size={14} aria-hidden="true" />
          </span>
        </HubTooltip>
      )}
    </span>
  );
}

/** The muted and deafened marks of a person's tile. */
function TileFlags({ tile }: { tile: CallTile }) {
  const voice = useI18n().messages.voice;
  return (
    <span className="call-tile-flags" aria-hidden="true">
      {tile.state === "camera-off" && <VideoOff size={13} />}
      {tile.sound && <ScreenShare size={13} aria-label={voice.listening} />}
    </span>
  );
}

/** The watched stream's last 10 s, in the words of the voice catalog (M6; design 4.13). */
function ViewerStats({ mediaKey }: { mediaKey: string }) {
  const { messages } = useI18n();
  const text = messages.voice;
  const stats = useMediaStats(mediaKey);
  const path = stats?.path === "direct" ? text.pathDirect
    : stats?.path === "relay" ? text.pathRelayed : null;
  return (
    <HubPopover
      label={text.statsTitle}
      title={text.statsTitle}
      closeLabel={messages.screenShare.statsClose}
      size="md"
      trigger={{
        render: (props) => (
          <button
            {...props}
            type="button"
            className="hub-icon-button"
            data-scope="icon-button"
            data-part="root"
            data-size="sm"
            data-tone="neutral"
            data-call-part="viewer-stats"
            aria-label={text.statsTitle}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true"
              className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              <BarChart3 size={16} />
            </span>
          </button>
        ),
      }}
      renderContent={() => (
        <div data-scope="viewer-stats" data-part="body"
          className="hub-has-scope hub-scope-viewer-stats hub-has-part hub-part-body">
          {stats === null ? <p data-part="empty">{messages.screenShare.statsEmpty}</p> : <>
            <p data-part="row" data-numeric="">{text.statsReceived(Math.round(stats.receivedFps))}</p>
            <p data-part="row" data-numeric="">{text.statsDecoded(Math.round(stats.decodedFps))}</p>
            <p data-part="row" data-numeric="">
              {stats.delayMs === null ? text.statsDelayUnknown : text.statsDelay(stats.delayMs)}
            </p>
            <p data-part="row" data-numeric="">
              {text.statsFrozen(stats.frozenCount, Math.round(stats.frozenMs / 1000))}
            </p>
            <p data-part="row">{path === null ? text.statsPathUnknown
              : stats.rttMs === null ? path : `${path} \u00b7 ${text.rttShort(stats.rttMs)}`}</p>
          </>}
        </div>
      )}
    />
  );
}

/**
 * One tile. `onPin` is the stage's click: a press pins the tile, a second press unpins it. A screen
 * tile keeps Full screen, the volume when it has sound, the stream's stats, and Stop watching. This
 * device's own camera is its capture preview, mirrored, never decoded; its own screen is a small
 * live preview with Stop.
 */
export function CallTileView({ tile, onPin, size, onStopWatching }: {
  tile: CallTile; onPin(): void; size?: "big" | "small"; onStopWatching?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const voice = messages.voice;
  const screenWatched = tile.state === "screen-watched";
  const { fullscreen, toggle, present } = useFullscreenStage(screenWatched && tile.focused);
  const [pulse, setPulse] = useState(() => tile.kind === "screen" && !opened.has(tile.id));
  // A screen that opened on its own counts as seen: a later card for it does not pulse.
  useEffect(() => {
    if (tile.state === "screen-watched") opened.add(tile.id);
  }, [tile.state, tile.id]);
  // Drawing on a screen this device watches: its Draw button and the layer over the picture.
  const draw = useStreamDraw(tile.kind === "screen" ? tile.key : null, screenWatched && tile.focused);
  // Control of that screen: its Request/Stop button, the capturing layer and the banner.
  const memberNames = useKnownMemberNames();
  const controlName = (peer: { accountId: string; deviceId: string }): string =>
    memberNames.get(peer.accountId)
    ?? (knownContactProfile(peer.accountId)?.displayName.trim()
      || messages.people.unnamedPerson(peer.accountId.slice(0, 4).toUpperCase()));
  const control = useStreamControl(
    tile.kind === "screen" ? tile.key : null,
    screenWatched && tile.focused,
    controlName,
  );
  const held = stageHoldKey(tile);
  useEffect(() => (held === null ? undefined : mediaRegistry.holdStage(held)), [held]);
  const share = useShareState(screenPublisher);
  const picture = (() => {
    switch (tile.state) {
      case "own-camera":
        return <SelfCameraPicture />;
      case "own-screen":
        return tile.offPage ? null : (
          <ShareLocalPreview key={share.sourceRevision} stream={share.preview}
            label={voice.ownScreen} surface={share.surface}
            generation={share.generation} native={share.nativePreview} />
        );
      case "live":
      case "screen-watched":
        return <RemotePicture tile={tile} />;
      case "connecting":
        return <span className="call-tile-avatar">
          <HubAvatar seed={tile.accountId} name={tile.name}
            size="stage" stage standalone={false} />
        </span>;
      case "reconnecting":
        return <>
          <RemotePicture tile={tile} />
          <span className="call-tile-avatar call-tile-over" data-dim="">
            <HubAvatar seed={tile.accountId} name={tile.name}
              size="stage" stage standalone={false} />
          </span>
        </>;
      case "paused":
      case "full":
      case "cannot-play":
      case "camera-off":
        return <span className="call-tile-avatar">
          <HubAvatar seed={tile.accountId} name={tile.name}
            size="stage" stage standalone={false} />
        </span>;
      case "screen-not-watched":
        return <span className="call-tile-avatar call-tile-card">
          <ScreenShare size={28} aria-hidden="true" />
          <span className="call-tile-card-live">{voice.live}</span>
        </span>;
    }
  })();
  const name = tile.kind === "screen" && tile.state !== "own-screen"
    ? voice.screenOf(tile.name) : tile.name;
  const failedKey = tile.state === "cannot-play" ? tile.key : null;
  const spinner = tile.state === "connecting" || tile.state === "reconnecting";
  return present(
    <li className="call-tile" data-kind={tile.kind} data-state={tile.state}
      data-local={tile.peer === null ? "" : undefined}
      data-size={size}
      data-pulse={pulse && tile.state === "screen-not-watched" && !tile.alternate &&
        !opened.has(tile.id) ? "" : undefined}
      data-offpage={tile.offPage ? "" : undefined}
      data-orientation={tile.orientation ?? undefined}
      data-fullscreen={fullscreen ? "" : undefined}
      data-pinned={tile.pinned ? "" : undefined}
      data-drawing={draw.drawing ? "" : undefined}
      data-controlling={control.controlling ? "" : undefined}
      data-flip-key={tileFlipKey(tile)} data-call-tile="">
      <div className="call-tile-body" data-part="video">{picture}</div>
      {draw.layer}
      {control.layer}
      {control.banner}
      {spinner && <span className="call-tile-spinner"><HubSpinner size={24} /></span>}
      {failedKey !== null && (
        <div className="call-tile-watch">
          <HubButton size="sm" onClick={() => callMediaRuntime.retryWatch(failedKey)}>
            {messages.common.retry}
          </HubButton>
          {tile.screen && (
            <HubButton size="sm" onClick={() => {
              if (onStopWatching !== undefined) onStopWatching();
              else void callMediaRuntime.stopScreen();
            }}>{text.stopWatching}</HubButton>
          )}
        </div>
      )}
      {tile.state === "full" && (
        <span className="call-tile-note" data-part="full-note" role="status">
          {voice.streamerFull}
        </span>
      )}
      {tile.state === "screen-not-watched" && tile.peer !== null && (
        <div className="call-tile-watch" data-card="">
          <HubButton size="sm" icon={<Eye size={15} aria-hidden="true" />}
            data-call-part={tile.alternate ? "switch" : "watch"}
            onClick={() => {
              opened.add(tile.id);
              setPulse(false);
              void callMediaRuntime.watchScreen(tile.peer!);
            }}>
            {tile.alternate ? voice.switchStream : voice.watch}
          </HubButton>
        </div>
      )}
      {tile.state === "screen-watched" && !tile.focused && (
        <div className="call-tile-watch-focus" data-part="watch-focus">
          <HubButton size="sm" icon={<Eye size={15} aria-hidden="true" />}
            data-call-part="watch" onClick={onPin}>
            {voice.watch}
          </HubButton>
        </div>
      )}
      {tile.state === "own-screen" && (
        <div className="call-tile-watch" data-own-screen="">
          <span data-truncate="">{voice.ownScreen}</span>
          <HubButton size="sm" variant="danger" data-call-part="stop-screen"
            onClick={() => void screenPublisher.stop()}>
            {text.stop}
          </HubButton>
        </div>
      )}
      {screenWatched && tile.focused && (
        <div className="call-tile-bar" data-part="bar">
          {tile.sound && <StreamVolumeControl />}
          {tile.key !== null && <ViewerStats mediaKey={tile.key} />}
          {control.button}
          {draw.button}
          <HubIconButton size="sm" data-call-part="fullscreen"
            label={fullscreen ? text.exitFullScreen : text.fullScreen}
            pressed={fullscreen}
            icon={fullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
            onClick={toggle} />
          <HubIconButton size="sm" data-call-part="stop-watching"
            label={text.stopWatchingLabel(tile.name)}
            icon={<Eye size={16} />}
            onClick={() => {
              if (onStopWatching !== undefined) onStopWatching();
              else void callMediaRuntime.stopScreen();
            }} />
        </div>
      )}
      {tile.state !== "own-screen" && <TileLabel tile={tile} name={name} />}
      {tile.kind === "camera" && tile.state !== "own-camera" && <TileFlags tile={tile} />}
      {tile.state === "own-camera" && (
        <div className="call-tile-controls" data-part="controls">
          <SelfCameraControls muted={false} muteDisabled onMute={() => undefined} />
        </div>
      )}
      {(tile.state === "live" || tile.state === "paused" || tile.state === "full" ||
        tile.state === "camera-off") &&
        tile.peer !== null && (
        <button type="button" className="call-tile-pin" data-call-part="pin"
          aria-pressed={tile.pinned}
          aria-label={tile.pinned ? messages.voice.cameraUnfocus(tile.name)
            : messages.voice.cameraFocus(tile.name)}
          onClick={onPin} />
      )}
      {screenWatched && (
        <button type="button" className="call-tile-pin" data-call-part="pin"
          aria-pressed={tile.focused} aria-label={voice.watch}
          onClick={event => {
            // A pointer press on the stream's bar is the bar's own; a key press has no point.
            const bar = event.currentTarget.parentElement
              ?.querySelector<HTMLElement>(":scope > .call-tile-bar")?.getBoundingClientRect();
            if (event.detail > 0 &&
              pressOnTileBar(event.clientX, event.clientY, bar ?? null)) return;
            onPin();
          }} />
      )}
    </li>
  );
}
