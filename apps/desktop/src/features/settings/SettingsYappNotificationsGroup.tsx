// Settings: "Yapps can send notifications" (2026-11-29). One switch for every Yapp's reminders on
// this device, kept by the host with the reminders themselves (`webxdc/notify.rs`): off fires none,
// keeps each Yapp's own answer and waiting reminders, and turning it on again drops what came due
// meanwhile instead of firing it late.

import { useEffect, useState } from "react";

import { setYappNotificationsEnabled, yappNotificationsEnabled } from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "./SettingsPage";

export function SettingsYappNotificationsGroup() {
  const { messages } = useI18n();
  const text = messages.webxdc;
  // Null until the host answered; a host that cannot answer shows nothing.
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    void yappNotificationsEnabled().then(
      (next) => {
        if (live) setEnabled(next);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, []);

  if (enabled === null) return null;
  return (
    <SettingsGroup title={text.settingsGroup}>
      <HubSwitch
        checked={enabled}
        busy={busy}
        label={text.settingsNotifications}
        description={text.settingsNotificationsDescription}
        onCheckedChange={(next) => {
          setBusy(true);
          void setYappNotificationsEnabled(next)
            .then(setEnabled, () => undefined)
            .finally(() => setBusy(false));
        }}
      />
    </SettingsGroup>
  );
}
