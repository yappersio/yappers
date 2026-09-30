import {
  notificationPreferencesStore,
  useNotificationPreferences,
  type NotificationPreferences,
  type NotificationSettingsPatch,
} from "../../app/notifications/notificationPreferences";
import { soundPlayer } from "../../app/notifications/notificationSounds";
import { useI18n } from "../../i18n/I18nProvider";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup, SettingsPage, SettingsRow } from "./SettingsPage";

/**
 * The notification settings of this device (plan slice T5): system notifications and whether they
 * show the message text, the look's sounds and their volume, and Do Not Disturb. Every control
 * writes the device preference store at once (`notificationPreferences.ts`); nothing is saved per
 * account or synced. Which Spaces and channels are muted is set where they are: the Space's menu in
 * the switcher and the bell in the channel header.
 */
export function SettingsNotificationsSection() {
  const { effective } = useAppearance();
  const preferences = useNotificationPreferences((state) => state.preferences);
  return (
    <SettingsNotificationsView
      preferences={preferences}
      onUpdate={notificationPreferencesStore.getState().update}
      onPlay={(volume) => soundPlayer.play("message", effective.experience, volume)}
    />
  );
}

/** The controls themselves, presentational so they render without the store. */
export function SettingsNotificationsView({
  preferences,
  onUpdate,
  onPlay,
}: {
  preferences: NotificationPreferences;
  onUpdate(patch: NotificationSettingsPatch): void;
  /** Plays the look's message sound at `volume` (0 to 100). */
  onPlay(volume: number): void;
}) {
  const { messages } = useI18n();
  const text = messages.notifications;

  return (
    <SettingsPage
      titleId="settings-notifications-title"
      scope={messages.settings.scopeDevice}
      title={text.title}
      description={text.description}
    >
      <SettingsGroup title={text.desktopGroup}>
        <HubSwitch
          checked={preferences.desktop}
          label={text.desktop}
          description={text.desktopDescription}
          onCheckedChange={(desktop) => onUpdate({ desktop })}
        />
        <HubSwitch
          checked={preferences.showContent}
          disabled={!preferences.desktop}
          label={text.showContent}
          description={text.showContentDescription}
          onCheckedChange={(showContent) => onUpdate({ showContent })}
        />
      </SettingsGroup>

      <SettingsGroup title={text.soundsGroup}>
        <HubSwitch
          checked={preferences.sounds}
          label={text.sounds}
          description={text.soundsDescription}
          onCheckedChange={(sounds) => onUpdate({ sounds })}
        />
        <HubSlider
          label={text.volume}
          value={preferences.volume}
          min={0}
          max={100}
          step={5}
          format={text.volumePercent}
          disabled={!preferences.sounds}
          onValueCommit={(volume) => {
            onUpdate({ volume });
            // The level just set, heard in the look's own sound.
            onPlay(volume);
          }}
        />
        <SettingsRow label={text.testSound}>
          <HubButton
            size="compact"
            disabled={!preferences.sounds || preferences.volume === 0}
            onClick={() => onPlay(preferences.volume)}
          >
            {messages.settings.playPreview}
          </HubButton>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title={text.uiSoundsGroup}>
        <HubSwitch
          checked={preferences.uiSounds}
          label={text.uiSounds}
          description={text.uiSoundsDescription}
          onCheckedChange={(uiSounds) => onUpdate({ uiSounds })}
        />
        <HubSlider
          label={text.uiVolume}
          value={preferences.volume}
          min={0}
          max={100}
          step={5}
          format={text.volumePercent}
          disabled={!preferences.uiSounds}
          onValueCommit={(volume) => {
            onUpdate({ volume });
            // The level just set, heard in the look's UI sound.
            onPlay(volume);
          }}
        />
        <HubSwitch
          checked={preferences.clickSounds}
          disabled={!preferences.uiSounds}
          label={text.clickSounds}
          description={text.clickSoundsDescription}
          onCheckedChange={(clickSounds) => onUpdate({ clickSounds })}
        />
      </SettingsGroup>

      <SettingsGroup>
        <HubSwitch
          checked={preferences.doNotDisturb}
          label={text.doNotDisturb}
          description={text.doNotDisturbDescription}
          onCheckedChange={(doNotDisturb) => onUpdate({ doNotDisturb })}
        />
      </SettingsGroup>

      <p data-scope="settings-page" data-part="note" data-type="caption">
        {text.mutesNote}
      </p>
    </SettingsPage>
  );
}
