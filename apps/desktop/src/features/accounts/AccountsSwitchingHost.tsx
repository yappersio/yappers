// The switch status (#156): the shared status dialog, one step line and no
// actions, from the click that asks for another account until the page
// reloads; the reloaded page reads the same notice until its first snapshot.

import { useI18n } from "../../i18n/I18nProvider";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { useSwitchingTarget } from "./switchingStore";

export function AccountsSwitchingHost() {
  const { messages } = useI18n();
  const target = useSwitchingTarget();
  if (target === null) return null;
  const text = messages.accounts;
  return (
    <HubStatusDialog
      open
      onClose={() => undefined}
      dismissLocked
      closeButton={false}
      title={text.menu.switch}
      closeLabel={messages.common.close}
      step={target.label === "" ? text.status.preparing : text.status.switching(target.label)}
      busy
    />
  );
}
