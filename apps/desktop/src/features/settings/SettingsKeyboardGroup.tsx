// The voice section's "Keyboard" group (design-system 10.12.5): the two
// fixed voice shortcuts (mute, deafen). The push-to-talk key itself is
// `ScopedVoiceSettings`'s own recorder, since the user chooses it there.

import { SHORTCUT_TABLE, shortcutKeyNames } from "../../app/shell/shortcuts";
import { useI18n } from "../../i18n/I18nProvider";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { SettingsGroup, SettingsRow } from "./SettingsPage";

export function SettingsKeyboardGroup() {
  const { messages } = useI18n();
  const names = {
    ctrl: messages.shell.keys.ctrl,
    alt: messages.shell.keys.alt,
    shift: messages.shell.keys.shift,
    keys: messages.shell.keys.names,
  };
  const muteKeys = shortcutKeyNames(SHORTCUT_TABLE.mute.display![0], names);
  const deafenKeys = shortcutKeyNames(SHORTCUT_TABLE.deafen.display![0], names);

  return (
    <SettingsGroup title={messages.settings.voiceKeyboardTitle}>
      <SettingsRow label={messages.shell.shortcuts.items.mute}>
        <HubKbd keys={muteKeys} />
      </SettingsRow>
      <SettingsRow label={messages.shell.shortcuts.items.deafen}>
        <HubKbd keys={deafenKeys} />
      </SettingsRow>
    </SettingsGroup>
  );
}
