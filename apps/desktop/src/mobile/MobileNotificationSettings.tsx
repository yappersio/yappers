import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubSwitch } from "../shared/ui/primitive/HubSwitch";
import { MobileSettingsGroup as SettingsGroup } from "./MobileSettingsGroup";
import type { NotificationPreferences, NotificationSettingsPatch } from "../app/notifications/notificationPreferences";
import "./MobileSettingsPage.css";
import { backgroundConnectionStatus, followNativeNotificationStatus, nativeNotificationStatus, openBatteryOptimizationSettings,
  openNativeNotificationSettings, refreshNativeNotificationStatus, requestNativeNotificationPermission, setBackgroundConnection,
  type BackgroundConnectionStatus } from "./androidNotifications";
import { FullScreenIntentOffer } from "./FullScreenIntentOffer";

export function MobileNotificationSettings({ preferences, onUpdate }: { preferences: NotificationPreferences; onUpdate(patch: NotificationSettingsPatch): void }) {
  const { messages } = useI18n();
  const text = messages.notifications;
  const status = useSyncExternalStore(followNativeNotificationStatus, nativeNotificationStatus, () => null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [background, setBackground] = useState<BackgroundConnectionStatus | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    let live = true;
    alive.current = true;
    const refresh = () => {
      void refreshNativeNotificationStatus().then(() => { if (live) setFailed(false); }, () => { if (live) setFailed(true); });
      void backgroundConnectionStatus().then((value) => { if (live) setBackground(value); }, () => undefined);
    };
    const resumed = () => { if (document.visibilityState === "visible") refresh(); };
    refresh();
    window.addEventListener("focus", refresh);
    window.addEventListener("pageshow", refresh);
    document.addEventListener("visibilitychange", resumed);
    return () => {
      live = false; alive.current = false;
      window.removeEventListener("focus", refresh);
      window.removeEventListener("pageshow", refresh);
      document.removeEventListener("visibilitychange", resumed);
    };
  }, []);
  async function enable() {
    if (busy) return;
    setBusy(true); setFailed(false);
    try { await requestNativeNotificationPermission(); } catch { if (alive.current) setFailed(true); }
    finally { if (alive.current) setBusy(false); }
  }
  function changeBackground(enabled: boolean) {
    setBackground((current) => current && { ...current, enabled });
    void setBackgroundConnection(enabled).then((value) => { if (alive.current) setBackground(value); }, () => { if (alive.current) setFailed(true); });
  }
  return <SettingsGroup title={text.mobileSystemTitle}>
    <HubSwitch label={text.mobileEnable} checked={preferences.desktop} onCheckedChange={(desktop) => onUpdate({ desktop })} />
    <HubSwitch label={text.showContent} description={text.showContentDescription} checked={preferences.showContent}
      disabled={!preferences.desktop} onCheckedChange={(showContent) => onUpdate({ showContent })} />
    {background !== null && <HubSwitch label={text.backgroundConnection} description={text.backgroundConnectionDescription}
      checked={background.enabled} onCheckedChange={changeBackground} />}
    {background?.enabled && background.batteryOptimized && <div className="mobile-settings-hint-row">
      <p data-type="caption">{text.batteryOptimized}</p>
      <HubButton size="sm" variant="secondary" onClick={() => void openBatteryOptimizationSettings().catch(() => { if (alive.current) setFailed(true); })}>{text.batteryOptimizedAction}</HubButton>
    </div>}
    <FullScreenIntentOffer status={status} onFailed={() => { if (alive.current) setFailed(true); }} />
    <p role="status" data-type="caption">{failed ? text.mobilePermissionFailed : status === null ? text.mobilePermissionLoading :
      status.enabled ? (status.audibleChannelEnabled && status.silentChannelEnabled ? text.mobilePermissionAllowed : text.mobileChannelBlocked) : text.mobilePermissionBlocked}</p>
    {status?.canRequest && <HubButton state={Boolean(busy) ? "busy" : "idle"} onClick={() => void enable()}>{text.mobilePermissionRequest}</HubButton>}
    <HubButton variant="secondary" onClick={() => void openNativeNotificationSettings().catch(() => { if (alive.current) setFailed(true); })}>{text.mobileOpenSystemSettings}</HubButton>
  </SettingsGroup>;
}
