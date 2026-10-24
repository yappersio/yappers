import { useSyncExternalStore } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import {
  PHOTO_AUTO_DOWNLOAD_CHOICES, photoAutoDownload, setPhotoAutoDownload, subscribeAutoDownloadPolicy,
  type PhotoAutoDownload,
} from "../../shared/files/autoDownloadPolicy";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { SettingsGroup, SettingsRow } from "./SettingsPage";

/** Which received files download on their own: photos by choice, everything else on a tap. */
export function AutoDownloadSettings() {
  const { messages } = useI18n();
  const text = messages.settings;
  const choice = useSyncExternalStore(subscribeAutoDownloadPolicy, photoAutoDownload, photoAutoDownload);
  const labels: Record<PhotoAutoDownload, string> = {
    everyone: text.autoDownloadEveryone,
    trusted: text.autoDownloadTrusted,
    wifi: text.autoDownloadWifi,
    never: text.autoDownloadNever,
  };
  // A desktop cannot tell its transport, so it offers no Wi-Fi choice.
  const options: SelectOption[] = PHOTO_AUTO_DOWNLOAD_CHOICES
    .filter((value) => value !== "wifi" || isMobileRuntime() || choice === "wifi")
    .map((value) => ({ value, label: labels[value] }));
  return (
    <SettingsGroup title={text.autoDownloadTitle}>
      <SettingsRow label={text.autoDownloadPhotos}>
        <HubSelect
          label={text.autoDownloadPhotos}
          labelVisibility="hidden"
          value={choice}
          onValueChange={(next) => setPhotoAutoDownload(next as PhotoAutoDownload)}
          options={options}
          placeholder={text.autoDownloadPhotos}
          width="match"
        />
      </SettingsRow>
      <SettingsRow label={text.autoDownloadOtherFiles}>
        <span data-scope="settings-page" data-part="value" data-type="meta"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-value"
        >
          {text.autoDownloadOnTap}
        </span>
      </SettingsRow>
    </SettingsGroup>
  );
}
