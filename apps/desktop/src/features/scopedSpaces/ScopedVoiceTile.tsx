import { anatomyProps } from "../../shared/ui/anatomy";
import { AudioLines, HeadphoneOff, Laptop, MicOff, Smartphone, Waypoints,
  Video } from "lucide-react";
import { memo, type CSSProperties, type ReactNode } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { ExperienceId } from "../../shared/theme/experiences";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { ParticipantLiveBadge } from "../screenShare/ParticipantLiveBadge";
import { usePersonProfileHost } from "../profile/PersonProfileHost";

import { ScopedVoiceBlockedTag } from "./ScopedBlockedNotice";
import { useNameLook } from "./ScopedRoleName";
import { VoiceLocalMuteFlag, useVoiceParticipantMenu,
  type VoiceParticipantMenuTargetProps } from "./ScopedVoiceParticipantMenu";
import {
  voiceDeviceCode,
  voiceTileState,
  type VoiceTileModel,
  type VoiceTilePath,
  type VoiceTileState,
} from "./voiceStageModel";

type VoiceText = ReturnType<typeof useI18n>["messages"]["voice"];

/**
 * The applied experience, for the few words that differ by concept and
 * cannot be a skin's choice: tooltips, which render in a layer of their own.
 */
export function useVoiceExperience(): ExperienceId {
  return useStore(appliedAppearanceStore, (state) => state.effective.experience);
}

/** The state chip's words; a participant whose speaking this device cannot know has none. */
function stateLabel(state: VoiceTileState, text: VoiceText): string | null {
  switch (state) {
    case "speaking":
      return text.speaking;
    case "muted":
      return text.muted;
    case "deafened":
      return text.deafened;
    case "listening":
      return text.listening;
    case "present":
      return null;
  }
}

function stateIcon(state: VoiceTileState): ReactNode {
  switch (state) {
    case "speaking":
      return <AudioLines size={15} aria-hidden="true" />;
    case "muted":
      return <MicOff size={14} aria-hidden="true" />;
    case "deafened":
      return <HeadphoneOff size={14} aria-hidden="true" />;
    case "listening":
    case "present":
      return null;
  }
}

/** The path's words: this device, the link's standing, and the measured round trip when presence has one. */
export function voicePathLabel(tile: VoiceTileModel, text: VoiceText): string | null {
  switch (tile.path) {
    case "self":
      return text.pathSelf;
    case "direct":
      return tile.rttMs === null ? text.pathDirect : text.pathDirectRtt(tile.rttMs);
    case "relayed":
      return tile.rttMs === null ? text.pathRelayed : text.pathRelayedRtt(tile.rttMs);
    case "connecting":
      return text.linkConnecting;
    case "reconnecting":
      return text.linkReconnecting;
    case "none":
      return null;
  }
}

/**
 * The short path of a tile's corner line (Relay's and Pixel City's dialects): the same facts, fewer
 * words. This device's corner says "You" already; its path is the inline mark.
 */
function pathShort(tile: VoiceTileModel, text: VoiceText): string | null {
  switch (tile.path) {
    case "self":
      return null;
    case "direct":
      return tile.rttMs === null ? text.pathDirect : text.pathDirectRtt(tile.rttMs);
    case "relayed":
      // The relay chip says it, once, on the card.
      return null;
    case "connecting":
      return text.linkConnecting;
    case "reconnecting":
      return text.linkReconnecting;
    case "none":
      return null;
  }
}

/**
 * The path as one inline mark beside the name, so it never adds a line: this device (a laptop, a
 * phone on phones), a relayed link's neutral sign, or the link's dot. Its words (with the round
 * trip) are its name and its tooltip, which a touch press opens too; the keyboard reaches them in
 * the person's menu, so the mark is no tab stop of its own.
 */
function VoicePathMark({ scope, path, label }: {
  scope: "voice-tile" | "voice-list-row"; path: VoiceTilePath; label: string;
}) {
  const Device = isMobileRuntime() ? Smartphone : Laptop;
  return (
    <HubTooltip content={label} revealOnPress>
      <span data-scope={scope} data-part="path-icon" data-path={path} role="img" aria-label={label}
        className={`hub-has-scope hub-scope-${scope} hub-has-part hub-part-path-icon`}>
        {path === "self" ? <Device size={14} aria-hidden="true" />
          : path === "relayed" ? <Waypoints size={12} aria-hidden="true" /> : (
            <span data-scope={scope} data-part="path-dot" aria-hidden="true"
              className={`hub-has-scope hub-scope-${scope} hub-has-part hub-part-path-dot`} />
          )}
      </span>
    </HubTooltip>
  );
}

/** A level meter of `bars` bars (the concepts' speaking chips); motion is the skin's, stopped under reduced motion. */
function Meter({ bars }: { bars: number }) {
  return (
    <span data-scope="voice-tile" data-part="meter" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-meter">
      {Array.from({ length: bars }, (_, index) => (
        <i key={index} />
      ))}
    </span>
  );
}

/**
 * One participant on the voice stage (design-system 10.3): the stage avatar
 * with the pack's stage speaking ring and a mute or deafen badge, the name
 * (in full, and the first word some dialects print; "(you)" for this
 * device), the path mark beside it (This device, Direct, Connecting..., Reconnecting..., in its
 * tooltip), the state chip (Speaking, Muted, Deafened, Listening), the relay chip on a relayed
 * tile (the one place a relayed link shows, a plain detail), and the Blocked
 * notice by the name of someone the reader blocked. Everything shown
 * comes from voice events and presence; the parts only a few dialects draw
 * (the corner line, the device code, the "You" tag, the ripples and the
 * level bar) are decoration beside words that carry the same facts, so they
 * are hidden from assistive technology. The ripples and the level bar stay
 * mounted and only animate while `speaking`, so a speaker change adds and
 * removes nothing. A person's avatar and name open their profile without
 * leaving the call; the rest of the card is read, and the person's menu
 * (right-click, the Menu key or Shift+F10) on anyone but this device offers
 * their volume here, Mute for me and the person actions of `spaceId`.
 * A device that shares its screen wears the LIVE badge under its avatar, with
 * one click to watch (`onWatch`); the tile says `data-live`, for a look whose
 * name rides up over the avatar to step below the badge. While the person's
 * camera shows (`video`), the same card keeps its size and its face becomes the
 * picture (`data-video`): the picture is the card's one button, which enlarges
 * it (`data-focused`), with the avatar, name and mute marks over its corner and
 * this device's own controls over its foot.
 */
export const ScopedVoiceTile = memo(function ScopedVoiceTile({
  tile,
  speaking,
  spaceId,
  onWatch,
  video,
  pressable = false,
  callRole,
  flipKey,
  onActivate,
  activateLabel,
}: {
  tile: VoiceTileModel;
  /** Whether the speaking set holds this device now. */
  speaking: boolean;
  /** The Space of the channel: the person's menu offers their person actions in it. */
  spaceId?: string;
  /** Watches this device's stream; a tile that is live offers it. */
  onWatch?(): void;
  /** The person's camera, shown as the card's face. */
  video?: VoiceTileVideo;
  pressable?: boolean;
  /** In a one-to-one call: the whole-stage picture, or the small draggable one. */
  callRole?: "big" | "pip";
  /** The call's stable key for an element that moves between the grid and the enlarged slot. */
  flipKey?: string;
  /** A tile with no camera enlarges on a press of its whole face. */
  onActivate?(): void;
  /** The activation button's name (the person's name is already in the card). */
  activateLabel?: string;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const profileHost = usePersonProfileHost();
  const openProfile = profileHost === null || tile.accountId.trim().length === 0
    ? null
    : (anchor: HTMLElement) => profileHost(tile.accountId, anchor, spaceId);
  const menu = useVoiceParticipantMenu({
    accountId: tile.accountId,
    name: tile.name,
    isLocal: tile.isLocal,
    spaceId: spaceId ?? null,
    pressable,
    detail: voicePathLabel(tile, text),
  });
  const { onContextMenu, ...menuTargetProps } = menu.targetProps;
  const state = voiceTileState(tile.baseState, speaking);
  const shownSpeaking = state === "speaking";
  const label = stateLabel(state, text);
  const path = voicePathLabel(tile, text);
  const corner = pathShort(tile, text);
  const look = useNameLook(tile.accountId);
  // The LIVE badge, in the card's flow between the avatar and the name (test 0.0.1 #92), or
  // over a camera picture's corner; one click on its Watch watches (#191).
  const liveBadge = tile.live && (
    <span data-scope="voice-tile" data-part="live" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-live">
      <ParticipantLiveBadge
        accountId={tile.accountId}
        deviceId={tile.deviceId}
        name={tile.name}
        own={tile.isLocal}
        blocked={tile.blocked}
        size="md"
        onWatch={onWatch}
      />
    </span>
  );
  // The name is the full one, cut with a tooltip that gives it back; some looks print the first
  // name and keep the full one as that same tooltip.
  const nameFull = openProfile === null ? (
    <span
      data-scope="voice-tile"
      data-part="name-full"
      data-truncate=""
      data-user-text=""
      style={look.style} className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-full"
    >
      {tile.name}
    </span>
  ) : (
    <button
      type="button"
      data-scope="voice-tile"
      data-part="name-full"
      data-truncate=""
      data-user-text=""
      data-focus-origin="person-profile-trigger"
      aria-label={messages.messages.openProfile(tile.name)}
      aria-haspopup="dialog"
      style={look.style} className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-full"
      onClick={(event) => {
        event.stopPropagation();
        openProfile(event.currentTarget);
      }}
    >
      {tile.name}
    </button>
  );
  const nameFirst = openProfile === null ? (
    <span
      data-scope="voice-tile"
      data-part="name-first"
      data-truncate=""
      data-user-text=""
      style={look.style}
      aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-first"
    >
      {tile.firstName}
    </span>
  ) : (
    // Some looks draw the first name and keep the full one for assistive technology; the
    // visible first name takes the profile too, never only the avatar (#192).
    <button
      type="button"
      tabIndex={-1}
      data-scope="voice-tile"
      data-part="name-first"
      data-truncate=""
      data-user-text=""
      style={look.style}
      aria-hidden="true"
      className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-first"
      onClick={(event) => {
        event.stopPropagation();
        openProfile(event.currentTarget);
      }}
    >
      {tile.firstName}
    </button>
  );
  // The one place a relayed link shows on the card: a plain detail, never a warning.
  const relayChip = (
    <span data-scope="voice-tile" data-part="relay-chip" data-type="caption" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-chip">
      <span data-scope="voice-tile" data-part="relay-chip-label" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-chip-label">
        {text.viaRelay}
      </span>
      {tile.rttMs !== null && (
        <span data-scope="voice-tile" data-part="relay-chip-rtt" data-numeric="" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-chip-rtt">
          {text.rttShort(tile.rttMs)}
        </span>
      )}
    </span>
  );

  return (
    <li
      {...anatomyProps("li", {
"data-scope": "voice-tile",
"data-part": "root",
"data-state": state,
"data-path": tile.path,
"data-local": tile.isLocal ? "" : undefined,
"data-live": tile.live ? "" : undefined,
"data-speaking": shownSpeaking ? "" : undefined,
"data-video": video ? "" : undefined,
"data-focused": video?.focused ? "" : undefined,
"data-call-role": callRole,
"data-flip-key": flipKey,
...(video ? {} : pressable ? { onContextMenu } : menu.targetProps)
})}
    >
      <span data-scope="voice-tile" data-part="frame" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-frame">
        <span data-scope="voice-tile" data-part="corner" data-corner="top-start" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="top-end" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="bottom-start" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="bottom-end" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
      </span>
      <span data-scope="voice-tile" data-part="topline" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-topline">
        <span data-scope="voice-tile" data-part="topline-path" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-topline-path">
          {corner}
        </span>
        {!tile.isLocal && (
          <span data-scope="voice-tile" data-part="device-code" data-numeric="" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-device-code">
            {voiceDeviceCode(tile.deviceId)}
          </span>
        )}
        {tile.isLocal && (
          <span data-scope="voice-tile" data-part="you-tag" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-you-tag">
            {text.youTag}
          </span>
        )}
      </span>
      <span data-scope="voice-tile" data-part="avatar" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-avatar">
        <span data-scope="voice-tile" data-part="ripples" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-ripples">
          <i />
          <i />
        </span>
        <HubAvatar
          seed={tile.accountId}
          name={tile.name}
          size="stage"
          stage
          speaking={shownSpeaking}
          standalone={false}
        />
        {openProfile !== null && (
          <button type="button" tabIndex={-1} aria-hidden="true"
            data-scope="voice-tile" data-part="avatar-open"
            className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-avatar-open"
            onClick={(event) => {
              event.stopPropagation();
              openProfile(
                event.currentTarget
                  .closest('[data-scope="voice-tile"]')
                  ?.querySelector<HTMLElement>('button[data-part="name-full"]') ??
                  event.currentTarget,
              );
            }}
          />
        )}
        {(state === "muted" || state === "deafened") && (
          <span data-scope="voice-tile" data-part="badge" data-state={state} aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-badge">
            {state === "muted" ? <MicOff size={16} /> : <HeadphoneOff size={16} />}
          </span>
        )}
      </span>
      {liveBadge}
      {tile.path === "relayed" && relayChip}
      <span data-scope="voice-tile" data-part="name" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name">
        <HubTooltip kind="truncation" content={tile.name}>{nameFull}</HubTooltip>
        <HubTooltip kind="truncation" content={tile.name}>{nameFirst}</HubTooltip>
        {look.badge}
        {tile.isLocal && (
          <small data-scope="voice-tile" data-part="you" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-you">
            {text.youSuffix}
          </small>
        )}
        {tile.isLocal && (
          <span data-scope="voice-tile" data-part="name-you-tag" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-you-tag">
            {text.youTag}
          </span>
        )}
        {path !== null && tile.path !== "relayed" && (
          <VoicePathMark scope="voice-tile" path={tile.path} label={path} />
        )}
        {tile.blocked && <ScopedVoiceBlockedTag />}
        <VoiceLocalMuteFlag accountId={tile.accountId} scope="voice-tile" />
      </span>
      <span data-scope="voice-tile" data-part="state" data-state={state} className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-state">
        {stateIcon(state)}
        {shownSpeaking && <Meter bars={5} />}
        {state === "muted" ? (
          <HubTooltip kind="description" content={label}>
            <span>
              <span aria-hidden="true">{text.mutedShort}</span>
              <HubVisuallyHidden>{label}</HubVisuallyHidden>
            </span>
          </HubTooltip>
        ) : label}
      </span>
      <span data-scope="voice-tile" data-part="level" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-level">
        <i />
      </span>
      {!video && ((pressable && menu.available) || onActivate) && (
        <button type="button"
          {...(pressable && menu.available ? menuTargetProps : { onClick: onActivate })}
          data-scope="voice-tile" data-part="tile-activate"
          aria-label={pressable && menu.available ? text.participantActions(tile.name) : activateLabel}
          className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-tile-activate" />
      )}
      {video && <VoiceVideoFace tile={tile} video={video} menu={menu.targetProps}
        lookStyle={look.style} live={liveBadge} />}
      {menu.layer}
    </li>
  );
});

/** A card's camera: the picture, its own controls (this device's), and what enlarging it does. */
export interface VoiceTileVideo {
  picture: ReactNode;
  controls?: ReactNode;
  focused: boolean;
  onFocus(): void;
}

/**
 * The card's face while the camera shows, and the enlarged card's: the picture is one button that
 * enlarges the card or returns it (it also takes the person's menu, so the card stays one tab
 * stop), the corner label says who it is with their mute marks, and this device's controls sit
 * over the picture's foot.
 */
export function VoiceVideoFace({ tile, video, menu, lookStyle, live }: {
  tile: VoiceTileModel; video: VoiceTileVideo; menu: VoiceParticipantMenuTargetProps;
  lookStyle: CSSProperties | undefined;
  /** The LIVE badge of a device that also shares its screen, over the picture's corner. */
  live?: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const profile = usePersonProfileHost();
  const { tabIndex: _tabIndex, ...menuProps } = menu;
  const label = <>
    <HubAvatar seed={tile.accountId} name={tile.name} size="xs" standalone={false} />
    <span data-truncate="" data-user-text="" dir="auto" style={lookStyle}>{tile.name}</span>
    {tile.isLocal && <small>{text.youSuffix}</small>}
    {tile.deafened ? <HeadphoneOff size={14} /> : tile.muted ? <MicOff size={14} /> : null}
  </>;
  return <>
    <button type="button" {...menuProps} data-scope="voice-tile" data-part="video"
      className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-video"
      aria-pressed={video.focused}
      aria-label={video.focused ? text.cameraUnfocus(tile.name) : text.cameraFocus(tile.name)}
      onClick={video.onFocus}>
      {video.picture}
    </button>
    {profile === null ? (
      <span data-scope="voice-tile" data-part="video-label" aria-hidden="true"
        className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-video-label">
        {label}
      </span>
    ) : (
      <button type="button" data-scope="voice-tile" data-part="video-label"
        data-focus-origin="person-profile-trigger"
        aria-label={messages.messages.openProfile(tile.name)}
        aria-haspopup="dialog"
        className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-video-label"
        onClick={(event) => {
          event.stopPropagation();
          profile(tile.accountId, event.currentTarget);
        }}>
        {label}
      </button>
    )}
    {live && <span data-scope="voice-tile" data-part="video-live"
      className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-video-live">{live}</span>}
    {video.controls && <span role="group" aria-label={text.callControls}
      data-scope="voice-tile" data-part="video-controls"
      className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-video-controls">
      {video.controls}
    </span>}
  </>;
}

/**
 * One participant in the stage's compact list, used past 25 participants
 * (design-system 10.3): the same facts as a tile in one row, the same profile
 * action and menu of the person, and the LIVE badge of a device that shares its screen.
 */
export const ScopedVoiceListRow = memo(function ScopedVoiceListRow({
  tile,
  speaking,
  spaceId,
  onWatch,
}: {
  tile: VoiceTileModel;
  speaking: boolean;
  /** The Space of the channel: the person's menu offers their person actions in it. */
  spaceId?: string;
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const profileHost = usePersonProfileHost();
  const openProfile = profileHost === null || tile.accountId.trim().length === 0
    ? null
    : (anchor: HTMLElement) => profileHost(tile.accountId, anchor, spaceId);
  const menu = useVoiceParticipantMenu({
    accountId: tile.accountId,
    name: tile.name,
    isLocal: tile.isLocal,
    spaceId: spaceId ?? null,
    detail: voicePathLabel(tile, text),
  });
  const state = voiceTileState(tile.baseState, speaking);
  const label = stateLabel(state, text);
  const path = voicePathLabel(tile, text);
  const look = useNameLook(tile.accountId);

  return (
    <li
      {...anatomyProps("li", {
"data-scope": "voice-list-row",
"data-part": "root",
"data-state": state,
"data-path": tile.path,
"data-speaking": state === "speaking" ? "" : undefined,
...(menu.targetProps)
})}
    >
      {openProfile === null ? (
        <HubAvatar
          seed={tile.accountId}
          name={tile.name}
          size="lg"
          speaking={state === "speaking"}
          standalone={false}
        />
      ) : (
        <button type="button" tabIndex={-1} aria-hidden="true"
          data-scope="voice-list-row" data-part="avatar-open"
          className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-avatar-open"
          onClick={(event) => {
            event.stopPropagation();
            openProfile(
              event.currentTarget
                .closest('[data-scope="voice-list-row"]')
                ?.querySelector<HTMLElement>('[data-part="name"] button') ??
                event.currentTarget,
            );
          }}
        >
          <HubAvatar
            seed={tile.accountId}
            name={tile.name}
            size="lg"
            speaking={state === "speaking"}
            standalone={false}
          />
        </button>
      )}
      <span data-scope="voice-list-row" data-part="name" className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-name">
        <HubTooltip kind="truncation" content={tile.name}>{openProfile === null ? (
          <span data-truncate="" data-user-text="" style={look.style}>
            {tile.name}
          </span>
        ) : (
          <button type="button" data-truncate="" data-user-text=""
            data-focus-origin="person-profile-trigger"
            aria-label={messages.messages.openProfile(tile.name)}
            aria-haspopup="dialog"
            style={look.style}
            onClick={(event) => {
              event.stopPropagation();
              openProfile(event.currentTarget);
            }}
          >
            {tile.name}
          </button>
        )}</HubTooltip>
        {look.badge}
        {tile.video && <Video size={14} aria-label={messages.screenShare.camera} />}
        {tile.isLocal && (
          <small data-scope="voice-list-row" data-part="you" className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-you">
            {text.youSuffix}
          </small>
        )}
        {path !== null && <VoicePathMark scope="voice-list-row" path={tile.path} label={path} />}
        {tile.blocked && <ScopedVoiceBlockedTag />}
        <VoiceLocalMuteFlag accountId={tile.accountId} scope="voice-list-row" />
      </span>
      <span data-scope="voice-list-row" data-part="state" data-state={state} className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-state">
        {tile.live && (
          <ParticipantLiveBadge
            accountId={tile.accountId}
            deviceId={tile.deviceId}
            name={tile.name}
            own={tile.isLocal}
            blocked={tile.blocked}
            size="sm"
            onWatch={onWatch}
          />
        )}
        {stateIcon(state)}
        {label}
      </span>
      {menu.layer}
    </li>
  );
});
