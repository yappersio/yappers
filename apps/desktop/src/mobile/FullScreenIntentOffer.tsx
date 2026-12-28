import { useI18n } from "../i18n/I18nProvider";
import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import { HubButton } from "../shared/ui/primitive/HubButton";
import {
  fullScreenIntentMissing,
  openFullScreenIntentSettings,
  type AndroidNotificationStatus,
} from "./androidNotifications";

/** Shown only on Android while calls may not show on the locked screen. */
export function fullScreenIntentOfferVisible(
  status: AndroidNotificationStatus | null | undefined,
): boolean {
  return isAndroidRuntime() && fullScreenIntentMissing(status);
}

/** The full-screen call permission offer: one line and a button to its system page. */
export function FullScreenIntentOffer({ status, onFailed }: {
  status: AndroidNotificationStatus | null | undefined;
  onFailed?(): void;
}) {
  const { messages } = useI18n();
  if (!fullScreenIntentOfferVisible(status)) return null;
  const text = messages.notifications;
  return <div className="mobile-settings-hint-row">
    <p data-type="caption">{text.mobileFullScreenCalls}</p>
    <HubButton size="sm" variant="secondary"
      onClick={() => void openFullScreenIntentSettings().catch(() => onFailed?.())}>
      {text.mobileFullScreenAction}
    </HubButton>
  </div>;
}
