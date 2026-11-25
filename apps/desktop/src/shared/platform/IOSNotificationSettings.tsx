import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import type { NotificationPreferences, NotificationSettingsPatch } from "../../app/notifications/notificationPreferences";
import { followNativeNotificationStatus, nativeNotificationStatus, openNativeNotificationSettings,
  refreshNativeNotificationStatus, requestNativeNotificationPermission } from "../../mobile/androidNotifications";
import { MobileSettingsGroup } from "../../mobile/MobileSettingsGroup";
import { HubButton } from "../ui/primitive/HubButton";
import { HubSwitch } from "../ui/primitive/HubSwitch";

export function IOSNotificationSettings({ preferences, onUpdate }: {
  preferences: NotificationPreferences; onUpdate(patch: NotificationSettingsPatch): void;
}) {
  const { messages } = useI18n();
  const text = messages.notifications;
  const status = useSyncExternalStore(followNativeNotificationStatus, nativeNotificationStatus, () => null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    let live = true;
    alive.current = true;
    const refresh = () => void refreshNativeNotificationStatus().then(
      () => { if (live) setFailed(false); },
      () => { if (live) setFailed(true); },
    );
    refresh();
    window.addEventListener("focus", refresh);
    return () => { live = false; alive.current = false; window.removeEventListener("focus", refresh); };
  }, []);

  async function enable() {
    if (busy) return;
    setBusy(true); setFailed(false);
    try { await requestNativeNotificationPermission(); }
    catch { if (alive.current) setFailed(true); }
    finally { if (alive.current) setBusy(false); }
  }

  return <MobileSettingsGroup title={text.mobileSystemTitle}>
    <HubSwitch label={text.mobileEnable} checked={preferences.desktop} onCheckedChange={(desktop) => onUpdate({ desktop })} />
    <HubSwitch label={text.showContent} description={text.showContentDescription} checked={preferences.showContent}
      disabled={!preferences.desktop} onCheckedChange={(showContent) => onUpdate({ showContent })} />
    <p role="status" data-type="caption">{failed ? text.iosPermissionFailed : status === null ? text.mobilePermissionLoading :
      status.enabled ? (status.audibleChannelEnabled ? text.mobilePermissionAllowed : text.iosSoundLimited) : text.iosPermissionBlocked}</p>
    {status?.canRequest && <HubButton state={Boolean(busy) ? "busy" : "idle"} onClick={() => void enable()}>{text.mobilePermissionRequest}</HubButton>}
    <HubButton variant="secondary" onClick={() => void openNativeNotificationSettings().catch(() => { if (alive.current) setFailed(true); })}>{text.iosOpenSystemSettings}</HubButton>
    <p data-type="caption">{text.iosDeliveryScope}</p>
    <p data-type="caption">{text.iosSoundScope}</p>
  </MobileSettingsGroup>;
}
