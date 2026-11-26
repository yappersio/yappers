// Forward behaviour (docs/design/webxdc-extensions.md): content a newer Yappers wrote shows "needs
// a newer version" with this button, which opens the existing update flow: the updater dialog
// (a manual check), the Play Store where Play manages updates, and nothing on iOS, where the
// App Store does.

import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useI18n } from "../../i18n/I18nProvider";
import { checkForUpdates, openPlayStore, playManagesUpdates, updatesSupported } from "./updateStore";

/** What the Update button does on this platform; `null` where the app cannot start an update. */
export function updateYappersAction(): (() => Promise<void>) | null {
  if (playManagesUpdates()) return openPlayStore;
  if (updatesSupported()) return () => checkForUpdates(true);
  return null;
}

export function UpdateYappersButton({ size = "sm" }: { size?: "sm" | "md" }) {
  const { messages } = useI18n();
  const action = updateYappersAction();
  if (action === null) return null;
  return (
    <HubButton variant="secondary" size={size} onClick={() => void action()}>
      {messages.webxdc.webviewUpdate}
    </HubButton>
  );
}
