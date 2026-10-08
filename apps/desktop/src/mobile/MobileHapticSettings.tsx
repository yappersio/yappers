import { useSyncExternalStore } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { HubSwitch } from "../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "../features/settings/SettingsPage";
import { mobileHapticsEnabled, setMobileHapticsEnabled, subscribeMobileHaptics } from "./mobileHaptic";

export function MobileHapticSettings() {
  const text = useI18n().messages.notifications;
  const enabled = useSyncExternalStore(subscribeMobileHaptics, mobileHapticsEnabled, () => true);
  return <SettingsGroup title={text.hapticsGroup}>
    <HubSwitch checked={enabled} label={text.haptics} description={text.hapticsDescription}
      onCheckedChange={setMobileHapticsEnabled} />
  </SettingsGroup>;
}
