// Compact voice chip (design-system 9.7): below 900 px, while this device is
// in a voice channel, the title strip's status slot shows the voice session
// as a small button group -- the voice waveform (brighter while someone
// speaks), "channel / Space" (activating it opens the drawer with focus on
// the voice panel; the name truncates before the chip pushes the window
// controls away), mute and leave -- through the voice store's existing
// selectors and actions. It keeps its keyboard place after the status pill.
// While the drawer is open it stays mounted but hidden and inert (the drawer
// shows the voice panel), so the strip does not reflow and closing the
// drawer returns focus to it. P5 skins it.

import { AudioLines, MicOff, Mic, PhoneOff } from "lucide-react";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { useGroupCallPlace } from "../../features/groups/useGroupCallPlace";
import { scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { leaveScopedVoiceChannel, toggleScopedVoiceFlag } from "../../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useShellDrawer } from "./RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileVoiceAvailability.css";

export function VoiceChip({ accountId, spaces }: { accountId: string; spaces: readonly ScopedSpaceSummary[] }) {
  const { messages } = useI18n();
  const drawer = useShellDrawer();
  const channel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const mediaError = useScopedVoiceStore((state) => state.voice?.mediaError ?? null);
  const pending = useScopedVoiceStore((state) => state.pending);
  const speaking = useScopedVoiceStore((state) => state.speakers.speakers.length > 0);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(channel?.spaceId ?? ""));
  const group = useGroupCallPlace(accountId, channel?.spaceId ?? null);
  if (channel === null) return null;

  const channelName =
    channels?.kind === "channels"
      ? (channels.channels.find((candidate) => candidate.channelId === channel.channelId)?.name ?? null)
      : null;
  const spaceName = spaces.find((space) => space.spaceId === channel.spaceId)?.name ?? null;
  const place = group !== null ? group.label :
    channelName !== null && spaceName !== null
      ? messages.voice.channelInSpace(channelName, spaceName)
      : (channelName ?? spaceName ?? messages.voice.panelLabel);
  const text = messages.shell.voiceChip;

  return (
    <div
      data-scope="voice-chip"
      data-part="root"
      data-state={drawer.open ? "hidden" : undefined}
      role="group"
      aria-label={messages.voice.panelLabel}
      inert={drawer.open || undefined}
      className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-root"
    >
      <span data-scope="voice-chip" data-part="wave" data-speaking={speaking ? "" : undefined} aria-hidden="true"
        className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-wave"
      >
        <AudioLines size={14} />
      </span>
      <HubTooltip content={place}>
        <button
          type="button"
          data-scope="voice-chip"
          data-part="name"
          aria-label={text.open(place)}
          onClick={() => drawer.setOpen(true, "voice")}
          className="hub-has-scope hub-scope-voice-chip hub-has-part hub-part-name"
        >
          <span data-type="caption" data-truncate="" data-user-text="">
            {place}
          </span>
          {isMobileRuntime() && mediaError !== null && <span className="mobile-voice-availability" role="status">{messages.voice.mediaError(mediaError)}</span>}
        </button>
      </HubTooltip>
      <HubIconButton
        size="xs"
        data-voice-chip="mute"
        label={channel.muted ? text.unmute : text.mute}
        pressed={channel.muted}
        disabled={pending !== null}
        icon={channel.muted ? <MicOff size={14} aria-hidden="true" /> : <Mic size={14} aria-hidden="true" />}
        onClick={() => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")}
      />
      <HubIconButton
        size="xs"
        tone="danger"
        data-voice-chip="leave"
        label={text.leave}
        disabled={pending !== null}
        icon={<PhoneOff size={14} aria-hidden="true" />}
        onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)}
      />
    </div>
  );
}
