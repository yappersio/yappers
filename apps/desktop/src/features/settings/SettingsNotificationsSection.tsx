import {
  notificationPreferencesStore,
  useNotificationPreferences,
  type NotificationPreferences,
  type NotificationSettingsPatch,
} from "../../app/notifications/notificationPreferences";
import { soundPlayer } from "../../app/notifications/notificationSounds";
import {
  uiSoundPreferencesStore,
  useUISoundPreferences,
  type UISoundPreferences,
  type UISoundSettingsPatch,
} from "../../app/sounds/uiSoundPreferences";
import { uiSound } from "../../app/sounds/uiSounds";
import { useI18n } from "../../i18n/I18nProvider";
import { useAppearance } from "../../shared/theme/useAppearance";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup, SettingsPage, SettingsRow } from "./SettingsPage";
import { isAndroidRuntime, isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { isIosRuntime } from "../../shared/platform/iosRuntime";
import { IOSNotificationSettings } from "../../shared/platform/IOSNotificationSettings";
import { MobileHapticSettings } from "../../mobile/MobileHapticSettings";
import { MobileNotificationSettings } from "../../mobile/MobileNotificationSettings";
import { SettingsPushGroup } from "./SettingsPushGroup";

/**
 * The notification settings of this device (plan slice T5): system notifications and whether they
 * show the message text, the look's sounds and their volume, and Do Not Disturb; and the interface
 * sounds (test round 1, T47): the cues that answer the person's own actions, their volume of their
 * own, and a tap on every button click. Every control writes a device preference store at once
 * (`notificationPreferences.ts`, `uiSoundPreferences.ts`); nothing is saved per account or synced.
 * Which Spaces and channels are muted is set where they are: the Space's menu in the switcher and
 * the bell in the channel header.
 */
export function SettingsNotificationsSection() {
  const { effective } = useAppearance();
  const preferences = useNotificationPreferences((state) => state.preferences);
  const interfaceSounds = useUISoundPreferences((state) => state.preferences);
  return (
    <SettingsNotificationsView
      preferences={preferences}
      onUpdate={notificationPreferencesStore.getState().update}
      onPlay={(volume) => soundPlayer.play("message", effective.experience, volume)}
      interfaceSounds={interfaceSounds}
      onUpdateInterfaceSounds={uiSoundPreferencesStore.getState().update}
      onPlayInterfaceSound={() => uiSound("created")}
    />
  );
}

/** The controls themselves, presentational so they render without the stores. */
export function SettingsNotificationsView({
  preferences,
  onUpdate,
  onPlay,
  interfaceSounds,
  onUpdateInterfaceSounds,
  onPlayInterfaceSound,
}: {
  preferences: NotificationPreferences;
  onUpdate(patch: NotificationSettingsPatch): void;
  /** Plays the look's message sound at `volume` (0 to 100). */
  onPlay(volume: number): void;
  interfaceSounds: UISoundPreferences;
  onUpdateInterfaceSounds(patch: UISoundSettingsPatch): void;
  /** Plays an interface cue in the look at the volume just set. */
  onPlayInterfaceSound(): void;
}) {
  const { messages } = useI18n();
  const text = messages.notifications;
  const mobile = isMobileRuntime();

  return (
    <SettingsPage
      titleId="settings-notifications-title"
      scope={messages.settings.scopeDevice}
      title={text.title}
      description={mobile ? text.mobileDescription : text.description}
    >
      {mobile && <SettingsPushGroup />}
      {isAndroidRuntime() ? <MobileNotificationSettings preferences={preferences} onUpdate={onUpdate} /> : isIosRuntime() ? <IOSNotificationSettings preferences={preferences} onUpdate={onUpdate} /> : mobile ? <SettingsGroup title={text.mobileSystemTitle}>
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">
          {text.mobileSystemUnavailable}
        </p>
      </SettingsGroup> : <SettingsGroup title={text.desktopGroup}>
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
      </SettingsGroup>}

      {isAndroidRuntime() && <MobileHapticSettings />}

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
          checked={interfaceSounds.uiSounds}
          label={text.uiSounds}
          description={text.uiSoundsDescription}
          onCheckedChange={(uiSounds) => onUpdateInterfaceSounds({ uiSounds })}
        />
        <HubSlider
          label={text.uiVolume}
          value={interfaceSounds.volume}
          min={0}
          max={100}
          step={5}
          format={text.volumePercent}
          disabled={!interfaceSounds.uiSounds}
          onValueCommit={(volume) => {
            onUpdateInterfaceSounds({ volume });
            // The level just set, heard in the look's own cue.
            onPlayInterfaceSound();
          }}
        />
        <HubSwitch
          checked={interfaceSounds.clickSounds}
          disabled={!interfaceSounds.uiSounds}
          label={text.clickSounds}
          description={text.clickSoundsDescription}
          onCheckedChange={(clickSounds) => onUpdateInterfaceSounds({ clickSounds })}
        />
      </SettingsGroup>

      <SettingsGroup>
        <HubSwitch
          checked={preferences.doNotDisturb}
          label={text.doNotDisturb}
          description={mobile ? text.mobileDoNotDisturbDescription : text.doNotDisturbDescription}
          onCheckedChange={(doNotDisturb) => onUpdate({ doNotDisturb })}
        />
      </SettingsGroup>

      <p data-scope="settings-page" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
      >
        {text.mutesNote}
      </p>
    </SettingsPage>
  );
}
