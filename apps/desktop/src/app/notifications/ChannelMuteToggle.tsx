// The bell in a text channel's header (plan slice T5): pressed while this device has the channel
// muted. A muted channel makes no notification or sound and adds nothing to the badge on the app
// icon. Device-local, like every notification preference.

import { Bell, BellOff } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import {
  isChannelMuted,
  notificationPreferencesStore,
  useNotificationPreferences,
} from "./notificationPreferences";

/** The bell itself, presentational: pressed means muted; its label is the same in both states. */
export function ChannelMuteButton({ muted, onToggle }: { muted: boolean; onToggle(): void }) {
  const { messages } = useI18n();
  return (
    <HubIconButton
      label={messages.notifications.muteChannel}
      size="md"
      pressed={muted}
      icon={<Bell aria-hidden="true" />}
      iconAlt={<BellOff aria-hidden="true" />}
      onClick={onToggle}
    />
  );
}

export function ChannelMuteToggle({ spaceId, channelId }: { spaceId: string; channelId: string }) {
  const muted = useNotificationPreferences((state) =>
    isChannelMuted(state.preferences, spaceId, channelId),
  );
  return (
    <ChannelMuteButton
      muted={muted}
      onToggle={() => {
        notificationPreferencesStore.getState().setChannelMuted(spaceId, channelId, !muted);
      }}
    />
  );
}
