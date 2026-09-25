import { HeadphoneOff, Lock, MicOff, Settings, TriangleAlert, Volume2 } from "lucide-react";

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

import {
  orderedScopedVoiceParticipants,
  scopedVoiceDeviceKey,
  scopedVoiceLinkNotice,
} from "./scopedVoiceModel";

/**
 * One voice channel in the channel sidebar (plan slice V9): a button that
 * joins it -- moving from another voice channel -- rather than a link, since
 * a voice channel has no timeline to open, and under it the devices taking
 * part, this device first. `connected` marks the channel this device is in;
 * `joining` the one a join is moving to. Presentational: the sidebar passes
 * the channel's cached participants, who speaks in it and how to name an
 * account.
 *
 * Plan slice V9b: a settings gear sits after the join button, its own
 * button rather than nested in it, so a click opens the channel's settings
 * panel without joining. `onOpenSettings` is `null` for an account that may
 * not manage channels, in which case no gear renders at all; `settingsOpen`
 * marks it pressed while that channel names the open settings panel. The
 * gear stays in the tab order and reachable by keyboard always -- only its
 * opacity, in `scoped-voice.css`, hides it until the row is hovered or has
 * focus within it.
 */
export function ScopedVoiceChannelItem({
  channel,
  participants,
  connected,
  joining,
  busy,
  speaking,
  participantName,
  onJoin,
  onOpenSettings,
  settingsOpen,
}: {
  channel: ScopedChannelSummary;
  participants: readonly ScopedVoiceParticipant[];
  connected: boolean;
  joining: boolean;
  /** A voice command is running; joining waits for it. */
  busy: boolean;
  /** Device keys (`scopedVoiceDeviceKey`) speaking in this channel now. */
  speaking: ReadonlySet<string>;
  participantName(participant: ScopedVoiceParticipant): string;
  onJoin(): void;
  /** Opens this channel's settings panel; `null` while the account may not manage channels. */
  onOpenSettings: (() => void) | null;
  /** Whether the settings panel this gear opens currently names this channel. */
  settingsOpen: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const ordered = orderedScopedVoiceParticipants(participants);
  const label = connected
    ? text.connectedChannel(channel.name)
    : joining
      ? text.joiningChannel(channel.name)
      : text.joinChannel(channel.name);

  return (
    <>
      <button
        type="button"
        className="scoped-channel-link scoped-voice-channel-link"
        data-connected={connected ? "true" : "false"}
        data-private={channel.isPrivate ? "true" : undefined}
        aria-label={label}
        aria-busy={joining || undefined}
        disabled={busy && !connected}
        onClick={onJoin}
      >
        <Volume2 aria-hidden="true" size={15} />
        <span className="scoped-channel-name">{channel.name}</span>
        {channel.isPrivate && <Lock aria-hidden="true" size={13} />}
      </button>
      {onOpenSettings !== null && (
        <HubIconButton
          className="scoped-voice-channel-settings"
          label={text.channelSettingsFor(channel.name)}
          size="compact"
          aria-pressed={settingsOpen}
          onClick={onOpenSettings}
        >
          <Settings aria-hidden="true" size={13} />
        </HubIconButton>
      )}
      {ordered.length > 0 && (
        <ul
          className="scoped-voice-participants"
          aria-label={text.participantsLabel(channel.name)}
        >
          {ordered.map((participant) => (
            <ScopedVoiceParticipantRow
              key={scopedVoiceDeviceKey(participant.accountId, participant.deviceId)}
              participant={participant}
              name={participantName(participant)}
              speaking={speaking.has(
                scopedVoiceDeviceKey(participant.accountId, participant.deviceId),
              )}
            />
          ))}
        </ul>
      )}
    </>
  );
}

/**
 * One participant device: its avatar, ringed green while it speaks -- said
 * in words for assistive technology too -- its name, its mute and deafen
 * flags, and how this device's voice link to it stands. Only a relayed link
 * warns, with a tooltip saying why; a link still connecting or reconnecting
 * shows a quiet dot.
 */
export function ScopedVoiceParticipantRow({
  participant,
  name,
  speaking,
}: {
  participant: ScopedVoiceParticipant;
  name: string;
  speaking: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const notice = scopedVoiceLinkNotice(participant.link);

  return (
    <li className="scoped-voice-participant" data-speaking={speaking ? "true" : "false"}>
      <HubAvatar
        className="scoped-voice-avatar"
        size="compact"
        label={name}
        fallback={name}
        aria-hidden="true"
        data-speaking={speaking ? "true" : "false"}
      />
      <span className="scoped-voice-participant-name">{name}</span>
      {speaking && <span className="hub-visually-hidden">{text.speaking}</span>}
      {participant.muted && (
        <span className="scoped-voice-flag" role="img" aria-label={text.muted}>
          <MicOff aria-hidden="true" size={13} />
        </span>
      )}
      {participant.deafened && (
        <span className="scoped-voice-flag" role="img" aria-label={text.deafened}>
          <HeadphoneOff aria-hidden="true" size={13} />
        </span>
      )}
      {notice === "relayed" && (
        <HubTooltip label={text.linkRelayed(name)}>
          <span
            className="scoped-voice-link-warning"
            role="img"
            tabIndex={0}
            aria-label={text.linkRelayed(name)}
          >
            <TriangleAlert aria-hidden="true" size={13} />
          </span>
        </HubTooltip>
      )}
      {(notice === "connecting" || notice === "reconnecting") && (
        <span className="scoped-voice-link-pending" data-link={notice}>
          <span className="hub-visually-hidden">
            {notice === "connecting" ? text.linkConnecting : text.linkReconnecting}
          </span>
        </span>
      )}
    </li>
  );
}
