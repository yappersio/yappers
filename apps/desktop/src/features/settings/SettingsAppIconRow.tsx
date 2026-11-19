// Settings > Appearance > "Match app icon to look" (lane app-icon,
// 2026-11-19). Mobile only and off by default: desktop follows the look
// automatically, and iOS shows its own system notice when the alternate icon
// changes.

import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "./SettingsPage";

export interface SettingsAppIconRowProps {
  mobile: boolean;
  checked: boolean;
  onCheckedChange(checked: boolean): void;
}

export function SettingsAppIconRow({ mobile, checked, onCheckedChange }: SettingsAppIconRowProps) {
  const { messages } = useI18n();
  if (!mobile) return null;
  const text = messages.settings;
  return (
    <SettingsGroup>
      <HubSwitch
        checked={checked}
        label={text.appIconMatch}
        description={text.appIconMatchDescription}
        onCheckedChange={onCheckedChange}
      />
    </SettingsGroup>
  );
}
