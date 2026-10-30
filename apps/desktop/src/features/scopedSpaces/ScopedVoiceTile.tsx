import { anatomyProps } from "../../shared/ui/anatomy";
import { AudioLines, HeadphoneOff, Laptop, MicOff, Smartphone, TriangleAlert,
  Video } from "lucide-react";
import { memo, type ReactNode } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { ExperienceId } from "../../shared/theme/experiences";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { ParticipantLiveBadge } from "../screenShare/ParticipantLiveBadge";

import { ScopedVoiceBlockedTag } from "./ScopedBlockedNotice";
import { useNameLook } from "./ScopedRoleName";
import { VoiceLocalMuteFlag, useVoiceParticipantMenu } from "./ScopedVoiceParticipantMenu";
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
      return tile.rttMs === null ? text.pathRelayShort : text.pathRelayShortRtt(tile.rttMs);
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
 * phone on phones), a relayed link's warning sign, or the link's dot. Its words (with the round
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
          : path === "relayed" ? <TriangleAlert size={12} aria-hidden="true" /> : (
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
 * device), the path mark beside it (This device, Direct, Through a relay, Connecting...,
 * Reconnecting..., in its tooltip), the state chip (Speaking, Muted, Deafened, Listening), with
 * the relay note on a relayed tile, and the Blocked
 * notice by the name of someone the reader blocked. Everything shown
 * comes from voice events and presence; the parts only a few dialects draw
 * (the corner line, the device code, the "You" tag, the ripples and the
 * level bar) are decoration beside words that carry the same facts, so they
 * are hidden from assistive technology. The ripples and the level bar stay
 * mounted and only animate while `speaking`, so a speaker change adds and
 * removes nothing. A tile is read, never pressed; its one action is the menu
 * of the person (right-click, the Menu key or Shift+F10) on anyone but this
 * device: their volume here, Mute for me and the person actions of `spaceId`.
 * A device that shares its screen wears the LIVE badge under its avatar, with
 * one click to watch (`onWatch`); the tile says `data-live`, for a look whose
 * name rides up over the avatar to step below the badge.
 */
export const ScopedVoiceTile = memo(function ScopedVoiceTile({
  tile,
  speaking,
  spaceId,
  onWatch,
  picture,
  pressable = false,
}: {
  tile: VoiceTileModel;
  /** Whether the speaking set holds this device now. */
  speaking: boolean;
  /** The Space of the channel: the person's menu offers their person actions in it. */
  spaceId?: string;
  /** Watches this device's stream; a tile that is live offers it. */
  onWatch?(): void;
  picture?: ReactNode;
  pressable?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const menu = useVoiceParticipantMenu({
    accountId: tile.accountId,
    name: tile.name,
    isLocal: tile.isLocal,
    spaceId: spaceId ?? null,
    pressable,
    detail: voicePathLabel(tile, text),
  });
  const state = voiceTileState(tile.baseState, speaking);
  const shownSpeaking = state === "speaking";
  const label = stateLabel(state, text);
  const path = voicePathLabel(tile, text);
  const corner = pathShort(tile, text);
  const look = useNameLook(tile.accountId);
  const experience = useVoiceExperience();
  // The concepts that say it in the relayed chip's tooltip (Night Transit, Aperture).
  const relayHint =
    experience === "night" || experience === "lens" ? text.tileRelayHint(experience) : null;
  const relayChip = (
    <span data-scope="voice-tile" data-part="relay-chip" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-chip">
      <TriangleAlert size={13} />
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

  if (picture !== undefined) return (
    <li className="call-media-tile" data-speaking={shownSpeaking || undefined}
      aria-label={[tile.name, tile.muted && text.muted, tile.deafened && text.deafened]
        .filter(Boolean).join(", ")} {...menu.targetProps}>
      {picture}
      <span className="call-media-name" dir="auto" style={look.style}>
        {tile.name}{tile.isLocal && <small>{text.youSuffix}</small>}
        <VoiceLocalMuteFlag accountId={tile.accountId} scope="voice-tile" />
      </span>
      <span className="call-media-flags">
        {tile.muted && <MicOff size={14} aria-label={text.muted} />}
        {tile.deafened && <HeadphoneOff size={14} aria-label={text.deafened} />}
      </span>
      {menu.layer}
    </li>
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
...(menu.targetProps)
})}
    >
      <span data-scope="voice-tile" data-part="frame" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-frame">
        <span data-scope="voice-tile" data-part="corner" data-corner="top-start" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="top-end" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="bottom-start" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        <span data-scope="voice-tile" data-part="corner" data-corner="bottom-end" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-corner" />
        {tile.path === "relayed" && (
          <HubTooltip kind="description" content={text.relayNodeHint}>
            <span data-scope="voice-tile" data-part="relay-node" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-node" />
          </HubTooltip>
        )}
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
        {tile.path === "relayed" && (
          <span data-scope="voice-tile" data-part="relay-tag" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-tag">
            <TriangleAlert size={12} />
            {text.relayedTag}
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
        {(state === "muted" || state === "deafened") && (
          <span data-scope="voice-tile" data-part="badge" data-state={state} aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-badge">
            {state === "muted" ? <MicOff size={16} /> : <HeadphoneOff size={16} />}
          </span>
        )}
        {tile.path === "relayed" && (
          <span data-scope="voice-tile" data-part="relay-badge" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-badge">
            <TriangleAlert size={16} />
          </span>
        )}
        {tile.live && (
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
        )}
      </span>
      {tile.path === "relayed" &&
        (relayHint === null ? (
          relayChip
        ) : (
          <HubTooltip kind="description" content={relayHint}>
            {relayChip}
          </HubTooltip>
        ))}
      <span data-scope="voice-tile" data-part="name" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name">
        <span
          data-scope="voice-tile"
          data-part="name-full"
          data-truncate=""
          data-user-text=""
          style={look.style} className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-name-full"
        >
          {tile.name}
        </span>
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
        {path !== null && <VoicePathMark scope="voice-tile" path={tile.path} label={path} />}
        {tile.blocked && <ScopedVoiceBlockedTag />}
        <VoiceLocalMuteFlag accountId={tile.accountId} scope="voice-tile" />
      </span>
      <span data-scope="voice-tile" data-part="state" data-state={state} className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-state">
        {stateIcon(state)}
        {shownSpeaking && <Meter bars={5} />}
        {label}
      </span>
      {tile.path === "relayed" && (
        <span data-scope="voice-tile" data-part="relay-note" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-relay-note">
          <TriangleAlert size={14} aria-hidden="true" />
          <span>{text.relayNote}</span>
        </span>
      )}
      <span data-scope="voice-tile" data-part="level" aria-hidden="true" className="hub-has-scope hub-scope-voice-tile hub-has-part hub-part-level">
        <i />
      </span>
      {menu.layer}
    </li>
  );
});

/**
 * One participant in the stage's compact list, used past 25 participants
 * (design-system 10.3): the same facts as a tile in one row, and the same
 * menu of the person, and the LIVE badge of a device that shares its screen.
 */
export const ScopedVoiceListRow = memo(function ScopedVoiceListRow({
  tile,
  speaking,
  spaceId,
  onWatch,
  pressable = false,
}: {
  tile: VoiceTileModel;
  speaking: boolean;
  /** The Space of the channel: the person's menu offers their person actions in it. */
  spaceId?: string;
  onWatch?(): void;
  pressable?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const menu = useVoiceParticipantMenu({
    accountId: tile.accountId,
    name: tile.name,
    isLocal: tile.isLocal,
    spaceId: spaceId ?? null,
    pressable,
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
      <HubAvatar
        seed={tile.accountId}
        name={tile.name}
        size="lg"
        speaking={state === "speaking"}
        standalone={false}
      />
      <span data-scope="voice-list-row" data-part="name" className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-name">
        <span data-truncate="" data-user-text="" style={look.style}>
          {tile.name}
        </span>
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
      </span>
      <span data-scope="voice-list-row" data-part="state" data-state={state} className="hub-has-scope hub-scope-voice-list-row hub-has-part hub-part-state">
        {stateIcon(state)}
        {label}
      </span>
      {menu.layer}
    </li>
  );
});
