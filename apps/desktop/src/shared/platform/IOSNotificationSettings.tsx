import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import type { NotificationPreferences, NotificationSettingsPatch } from "../../app/notifications/notificationPreferences";
import { followNativeNotificationStatus, nativeNotificationStatus, openNativeNotificationSettings,
  refreshNativeNotificationStatus, requestNativeNotificationPermission } from "../../mobile/androidNotifications";
import { MobileSettingsGroup } from "../../mobile/MobileSettingsGroup";
import { HubButton } from "../ui/primitive/HubButton";
import { HubSwitch } from "../ui/primitive/HubSwitch";

const iosCopy = {
  en: {
    settings: "Open iOS notification settings",
    blocked: "System notifications are blocked. Allow them here or in iOS settings.",
    failed: "Notification settings couldn't be read. Try iOS settings.",
    limited: "Notification sounds are off in iOS settings.",
    delivery: "Yappers shows notifications while the app runs. Delivery can stop when iOS suspends or closes it; there are no push notifications.",
    sound: "Notification sounds use iOS sound settings. The app sound preview below is separate; zero volume also silences system notifications.",
  },
  tr: {
    settings: "iOS bildirim ayarlarını aç",
    blocked: "Sistem bildirimleri engellenmiş. Buradan veya iOS ayarlarından izin verebilirsiniz.",
    failed: "Bildirim ayarları okunamadı. iOS ayarlarını deneyin.",
    limited: "Bildirim sesleri iOS ayarlarında kapalı.",
    delivery: "Yappers, uygulama çalışırken bildirim gösterir. iOS uygulamayı askıya aldığında veya kapattığında bildirimler durabilir; push bildirimi gelmez.",
    sound: "Bildirim sesleri iOS ses ayarlarını kullanır. Aşağıdaki uygulama ses önizlemesi ayrıdır; sıfır ses düzeyi sistem bildirimlerini de susturur.",
  },
};

export function IOSNotificationSettings({ preferences, onUpdate }: {
  preferences: NotificationPreferences; onUpdate(patch: NotificationSettingsPatch): void;
}) {
  const { locale, messages } = useI18n();
  const text = messages.notifications;
  const copy = iosCopy[locale];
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
    <p role="status" data-type="caption">{failed ? copy.failed : status === null ? text.mobilePermissionLoading :
      status.enabled ? (status.audibleChannelEnabled ? text.mobilePermissionAllowed : copy.limited) : copy.blocked}</p>
    {status?.canRequest && <HubButton busy={busy} onClick={() => void enable()}>{text.mobilePermissionRequest}</HubButton>}
    <HubButton variant="secondary" onClick={() => void openNativeNotificationSettings().catch(() => { if (alive.current) setFailed(true); })}>{copy.settings}</HubButton>
    <p data-type="caption">{copy.delivery}</p>
    <p data-type="caption">{copy.sound}</p>
  </MobileSettingsGroup>;
}
