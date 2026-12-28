// The phone's permissions step (decision, 2026-10-25): after the chat mode and before the account,
// the microphone and notifications are asked for here once, so the first call or message does
// not stop on a system prompt. Each row shows its grant: Allow while the system can still ask,
// Open Settings once it no longer does. Nothing is required; Continue always goes on. A row the
// platform cannot answer is not shown, and with nothing left to ask the step passes by itself.

import { Bell, Check, Maximize2, Mic } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { fullScreenIntentMissing, openFullScreenIntentSettings, openNativeNotificationSettings, refreshNativeNotificationStatus, requestNativeNotificationPermission } from "../../mobile/androidNotifications";
import { openAppSettings } from "../../shared/platform/appSettings";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
import { microphonePermission, requestMicrophonePermission } from "../../shared/platform/microphonePermission";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { OnboardingCard } from "./OnboardingCard";

export type PermissionGrant = "checking" | "granted" | "ask" | "settings" | "unavailable";

export function permissionGrant(status: { permissionGranted: boolean; canRequest: boolean }): PermissionGrant {
  return status.permissionGranted ? "granted" : status.canRequest ? "ask" : "settings";
}

export interface Permission {
  read(): Promise<PermissionGrant>;
  request(): Promise<PermissionGrant>;
  openSettings(): void;
}

const MICROPHONE: Permission = {
  read: () => microphonePermission().then(permissionGrant),
  request: () => requestMicrophonePermission().then(permissionGrant),
  openSettings: () => openAppSettings("microphone"),
};
const NOTIFICATIONS: Permission = {
  read: () => refreshNativeNotificationStatus().then(permissionGrant),
  request: () => requestNativeNotificationPermission().then(permissionGrant),
  openSettings: () => void openNativeNotificationSettings().catch(() => undefined),
};
const FULL_SCREEN: Permission = {
  read: () => refreshNativeNotificationStatus().then((status) =>
    isAndroidRuntime() && fullScreenIntentMissing(status) ? "settings" : "unavailable"),
  request: async () => "settings",
  openSettings: () => void openFullScreenIntentSettings().catch(() => undefined),
};

async function readNotificationsOnPhone(): Promise<{ notice: PermissionGrant; fullScreen: "missing" | "hidden" }> {
  try {
    const status = await refreshNativeNotificationStatus();
    return {
      notice: permissionGrant(status),
      fullScreen: isAndroidRuntime() && fullScreenIntentMissing(status) ? "missing" : "hidden",
    };
  } catch {
    return { notice: "unavailable", fullScreen: "hidden" };
  }
}

export function PermissionsStep({ onContinue, onBack }: { onContinue(): void; onBack(): void }) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const [microphone, setMicrophone] = useState<PermissionGrant>("checking");
  const [notifications, setNotifications] = useState<PermissionGrant>("checking");
  const [fullScreen, setFullScreen] = useState<"missing" | "hidden">("hidden");
  const firstRead = useRef(true);

  useEffect(() => {
    let live = true;
    const read = () => {
      const settled = (grant: Promise<PermissionGrant>) => grant.catch((): PermissionGrant => "unavailable");
      void Promise.all([settled(MICROPHONE.read()), readNotificationsOnPhone()] as const).then(([mic, noticeResult]) => {
        if (!live) return;
        const notice = noticeResult?.notice ?? "unavailable";
        const locked = noticeResult?.fullScreen ?? "hidden";
        setMicrophone(mic);
        setNotifications(notice);
        setFullScreen(locked);
        const pending = (grant: PermissionGrant) => grant === "ask" || grant === "settings";
        if (firstRead.current && !pending(mic) && !pending(notice) && locked !== "missing") onContinue();
        firstRead.current = false;
      });
    };
    read();
    // Back from Settings, a grant may have changed there.
    const resumed = () => { if (document.visibilityState === "visible") read(); };
    document.addEventListener("visibilitychange", resumed);
    window.addEventListener("focus", resumed);
    window.addEventListener("pageshow", resumed);
    return () => {
      live = false;
      document.removeEventListener("visibilitychange", resumed);
      window.removeEventListener("focus", resumed);
      window.removeEventListener("pageshow", resumed);
    };
    // The step reads the platform once on entry and on every return to the foreground.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return <OnboardingCard step="permissions" size="lg" wordmark title={copy.permissionsTitle} lead={copy.permissionsLead}
    feedbackLines={0} back={{ label: messages.common.back, onBack }}
    actions={<HubButton variant="primary" onClick={onContinue}>{copy.continue}</HubButton>}>
    <ul className="onboarding-permissions">
      <PermissionRow icon={<Mic aria-hidden="true" />} name={copy.permissionMicrophone} hint={copy.permissionMicrophoneHint}
        grant={microphone} permission={MICROPHONE} onGrant={setMicrophone} />
      <PermissionRow icon={<Bell aria-hidden="true" />} name={copy.permissionNotifications} hint={copy.permissionNotificationsHint}
        grant={notifications} permission={NOTIFICATIONS} onGrant={setNotifications} />
      {fullScreen === "missing" && <PermissionRow icon={<Maximize2 aria-hidden="true" />}
        name={copy.permissionFullScreen} hint={copy.permissionFullScreenHint}
        grant="settings" permission={FULL_SCREEN} onGrant={() => undefined} />}
    </ul>
  </OnboardingCard>;
}

/** One grant's row (exported for the markup tests). */
export function PermissionRow({ icon, name, hint, grant, permission, onGrant }: {
  icon: ReactNode; name: string; hint: string; grant: PermissionGrant; permission: Permission; onGrant(grant: PermissionGrant): void;
}) {
  const copy = useI18n().messages.onboarding;
  const [busy, setBusy] = useState(false);
  if (grant === "unavailable") return null;
  async function ask() {
    setBusy(true);
    try { onGrant(await permission.request()); }
    catch { /* The row keeps its grant; Continue still goes on. */ }
    finally { setBusy(false); }
  }
  return <li className="onboarding-permission" data-grant={grant}>
    {icon}
    <strong>{name}</strong>
    <span>{hint}</span>
    <div className="onboarding-permission-control">
      {grant === "granted" ? <span className="onboarding-permission-granted"><Check aria-hidden="true" />{copy.permissionAllowed}</span>
        : grant === "ask" ? <HubButton size="sm" state={Boolean(busy) ? "busy" : "idle"} disabled={busy} onClick={() => void ask()} aria-label={`${copy.permissionAllow}: ${name}`}>{copy.permissionAllow}</HubButton>
        : grant === "settings" ? <HubButton size="sm" onClick={permission.openSettings} aria-label={`${copy.permissionOpenSettings}: ${name}`}>{copy.permissionOpenSettings}</HubButton>
        : null}
    </div>
  </li>;
}
