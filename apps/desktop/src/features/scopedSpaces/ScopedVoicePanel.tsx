import {
  AudioLines,
  HeadphoneOff,
  Headphones,
  Mic,
  MicOff,
  PhoneOff,
  Settings,
} from "lucide-react";
import { useEffect, type ReactNode } from "react";

import type { ScopedVoiceChannel, ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { SolidSurface } from "../../shared/ui/material/Surfaces";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { ScopedVoiceSettings } from "./ScopedVoiceSettings";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import {
  leaveScopedVoiceChannel,
  retryScopedVoiceMedia,
  toggleScopedVoiceFlag,
} from "./scopedVoiceActions";
import { scopedVoiceBindingLabel } from "./scopedVoiceKeyBinding";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import {
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceCommand,
} from "./scopedVoiceStore";

/**
 * The voice panel at the bottom left of the Spaces view while this device is
 * in a voice channel (plan slice V9): "Voice connected" with the channel and
 * its Space, mute, deafen, the device settings popover and disconnect. Mute
 * and deafen are toggles that state whether they are on. A media error shows
 * as a notice saying what to do, with a retry that opens the selected
 * devices again; a refused command shows its typed message. Reads the voice
 * store; the channel's name comes from its Space's cached channel list,
 * fetched here when the Space is not the one open.
 */
export function ScopedVoicePanelContainer({
  accountId,
  spaces,
}: {
  accountId: string;
  spaces: readonly ScopedSpaceSummary[];
}) {
  const voice = useScopedVoiceStore((state) => state.voice);
  const pending = useScopedVoiceStore((state) => state.pending);
  const errorCode = useScopedVoiceStore((state) => state.errorCode);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const globalShortcutStatus = useScopedVoiceStore((state) => state.globalShortcutStatus);
  const { messages } = useI18n();
  const channel = voice?.channel ?? null;
  const voiceSpaceId = channel?.spaceId ?? null;
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(voiceSpaceId ?? ""));
  const channelsMissing = channelsEntry === null;

  useEffect(() => {
    if (voiceSpaceId === null || !channelsMissing) return;
    void fetchScopedSpaceChannels(scopedSpaceQueryStore, voiceSpaceId);
  }, [voiceSpaceId, channelsMissing]);

  if (voice === null || channel === null) return null;
  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  return (
    <ScopedVoicePanel
      voice={voice}
      channel={channel}
      channelName={channels.find((item) => item.channelId === channel.channelId)?.name ?? null}
      spaceName={spaces.find((space) => space.spaceId === channel.spaceId)?.name ?? null}
      pending={pending}
      errorCode={errorCode}
      pushToTalkKey={scopedVoiceBindingLabel(shortcut.binding, messages.voice)}
      globalShortcutStatus={shortcut.global ? globalShortcutStatus : "inactive"}
      settings={<ScopedVoiceSettings />}
      onToggleMute={() =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")
      }
      onToggleDeafen={() =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "deafen")
      }
      onLeave={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)}
      onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)}
    />
  );
}

/** The panel itself, presentational so it renders without the store. */
export function ScopedVoicePanel({
  voice,
  channel,
  channelName,
  spaceName,
  pending,
  errorCode,
  pushToTalkKey,
  globalShortcutStatus,
  settings,
  onToggleMute,
  onToggleDeafen,
  onLeave,
  onRetryMedia,
}: {
  voice: ScopedVoiceState;
  channel: ScopedVoiceChannel;
  channelName: string | null;
  spaceName: string | null;
  pending: ScopedVoiceCommand | null;
  errorCode: string | null;
  pushToTalkKey: string;
  /** The global push-to-talk shortcut's standing, `inactive` when it is not asked for. */
  globalShortcutStatus: ScopedVoiceGlobalShortcutStatus;
  /** The device settings the gear opens. */
  settings: ReactNode;
  onToggleMute(): void;
  onToggleDeafen(): void;
  onLeave(): void;
  onRetryMedia(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const busy = pending !== null;
  const state =
    pending === "join" ? "joining" : voice.mediaError !== null ? "no_audio" : "connected";
  const place =
    channelName !== null && spaceName !== null
      ? text.channelInSpace(channelName, spaceName)
      : (channelName ?? spaceName);

  return (
    <SolidSurface as="section" className="scoped-voice-panel" aria-label={text.panelLabel}>
      <div className="scoped-voice-panel-status">
        <p className="scoped-voice-panel-state" data-state={state} role="status">
          <AudioLines aria-hidden="true" size={15} />
          {state === "joining"
            ? text.joining
            : state === "no_audio"
              ? text.connectedNoAudio
              : text.connected}
        </p>
        {place !== null && <p className="scoped-voice-panel-place">{place}</p>}
        {voice.pushToTalk && (
          <p
            className="scoped-voice-panel-ptt"
            data-transmitting={voice.transmitHeld ? "true" : "false"}
          >
            {voice.transmitHeld ? text.transmitting : text.pushToTalkHint(pushToTalkKey)}
          </p>
        )}
      </div>
      <div className="scoped-voice-panel-controls">
        <HubIconButton
          label={text.mute}
          size="compact"
          aria-pressed={channel.muted}
          disabled={busy}
          onClick={onToggleMute}
        >
          {channel.muted ? (
            <MicOff aria-hidden="true" size={15} />
          ) : (
            <Mic aria-hidden="true" size={15} />
          )}
        </HubIconButton>
        <HubIconButton
          label={text.deafen}
          size="compact"
          aria-pressed={channel.deafened}
          disabled={busy}
          onClick={onToggleDeafen}
        >
          {channel.deafened ? (
            <HeadphoneOff aria-hidden="true" size={15} />
          ) : (
            <Headphones aria-hidden="true" size={15} />
          )}
        </HubIconButton>
        <HubPopover
          label={text.settings}
          trigger={{
            render: (props) => (
              <button
                {...props}
                className="hub-icon-button hub-icon-button-compact"
                aria-label={text.settings}
              >
                <Settings aria-hidden="true" size={15} />
              </button>
            ),
          }}
          renderContent={() => settings}
        />
        <HubIconButton
          label={text.leave}
          size="compact"
          className="scoped-voice-leave"
          disabled={busy}
          onClick={onLeave}
        >
          <PhoneOff aria-hidden="true" size={15} />
        </HubIconButton>
      </div>
      {voice.mediaError !== null && (
        <div className="scoped-voice-panel-notice" role="alert">
          <p>{text.mediaError(voice.mediaError)}</p>
          <HubButton
            type="button"
            size="compact"
            busy={pending === "devices"}
            onClick={onRetryMedia}
          >
            {text.retryMedia}
          </HubButton>
        </div>
      )}
      {voice.pushToTalk && globalShortcutStatus === "failed" && (
        <p className="scoped-voice-panel-notice" role="alert">
          {text.globalShortcutFailed(pushToTalkKey)}
        </p>
      )}
      {errorCode !== null && (
        <p className="scoped-voice-panel-error" role="alert">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </SolidSurface>
  );
}
