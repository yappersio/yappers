// Settings > Privacy > Lock (decision, 2026-10-19): label left, switch right, results as toasts.
//   1. "Ask for password when opening": the app password, as a switch. On opens the set form,
//      off the remove form (with the current password), each in a dialog.
//   2. "Use fingerprint or face" (phone): shown when strong biometrics are enrolled and 1 is on.
//   3. "Ask to unlock for incoming calls" (phone, default on): off lets an incoming call be
//      answered on the lock screen with call controls only.
// Every change needs the app password (a fingerprint never counts), checked in Rust under the
// password throttle; a wrong one changes nothing. Desktop shows the first switch only.

import { useCallback, useEffect, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  disableBiometricUnlock,
  enableBiometricUnlock,
  lockSettingsStatus,
  setCallsRequireUnlock,
  type LockSettingsStatus,
} from "../../bridge/lockSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup } from "../settings/SettingsPage";
import { RemovePasswordForm, SetPasswordForm } from "./appPasswordForms";

type Change = { kind: "biometric"; on: boolean } | { kind: "calls"; on: boolean };

const setPasswordListeners = new Set<() => void>();

/**
 * Opens the mounted lock group's set-password form: the action of the toast a deadhand trigger
 * shows when it is tapped without an app password (decision, 2026-10-22).
 */
export function requestSetPassword(): void {
  for (const listener of setPasswordListeners) listener();
}

/** `revision` is the lock status's sequence: a set, change or removal reads the settings again. */
export function LockGroup({ passwordSet, revision = 0 }: { passwordSet: boolean; revision?: number }) {
  const { messages } = useI18n();
  const text = messages.lock.lockGroup;
  const phone = isMobileRuntime();
  const [settings, setSettings] = useState<LockSettingsStatus | null>(null);
  const [passwordForm, setPasswordForm] = useState<"set" | "remove" | null>(null);
  const [change, setChange] = useState<Change | null>(null);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const copy = { title: text.promptTitle, usePassword: text.promptUsePassword };

  const refresh = useCallback(() => {
    if (phone) void lockSettingsStatus().then(setSettings, () => undefined);
  }, [phone]);
  useEffect(refresh, [refresh, passwordSet, revision]);
  useEffect(() => {
    if (passwordSet) return undefined;
    const open = () => setPasswordForm("set");
    setPasswordListeners.add(open);
    return () => { setPasswordListeners.delete(open); };
  }, [passwordSet]);
  // Back from the phone's settings (a fingerprint enrolled or removed): read the status again.
  useEffect(() => {
    if (!phone) return undefined;
    const onVisible = () => { if (document.visibilityState === "visible") refresh(); };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [phone, refresh]);

  const say = (title: string, tone: "positive" | "danger" = "positive") =>
    toast.show({ tone, title, dedupeKey: "lock-settings", owner: "lock-settings" });

  function ask(next: Change) {
    if (!passwordSet) { say(text.needPassword, "danger"); return; }
    setTyped(""); setChange(next);
  }

  async function confirm() {
    if (change === null || typed === "" || busy) return;
    setBusy(true);
    try {
      if (change.kind === "calls") {
        await setCallsRequireUnlock(change.on, typed);
        say(change.on ? text.callsOn : text.callsOff);
      } else if (change.on) {
        await enableBiometricUnlock(typed, copy);
        say(text.biometricOn);
      } else {
        await disableBiometricUnlock(typed);
        say(text.biometricOff);
      }
    } catch (error) {
      const code = commandErrorCode(error);
      say(code === "app_password_wrong" ? text.wrong : code === "app_password_throttled" ? text.throttled
        : code === "biometric_cancelled" ? text.biometricCancelled : code === "biometric_lockout" ? text.biometricLockout
          : code === "biometric_invalidated" ? text.biometricChanged : text.failed, "danger");
    } finally {
      setBusy(false); setChange(null); setTyped(""); refresh();
    }
  }

  const done = (message: string) => { setPasswordForm(null); say(message); };
  return (
    <SettingsGroup title={text.title}>
      <HubSwitch label={text.askOnOpen} checked={passwordSet}
        onCheckedChange={(on) => setPasswordForm(on ? "set" : "remove")} />
      {phone && passwordSet && settings?.biometricAvailable === true && (
        <HubSwitch label={text.biometric} checked={settings.biometricEnabled} disabled={busy}
          onCheckedChange={(on) => ask({ kind: "biometric", on })} />
      )}
      {phone && (
        <HubSwitch label={text.callsRequireUnlock} checked={settings?.callsRequireUnlock ?? true} disabled={busy}
          onCheckedChange={(on) => ask({ kind: "calls", on })} />
      )}
      <HubDialog open={passwordForm !== null} onClose={() => setPasswordForm(null)} size="sm"
        title={passwordForm === "remove" ? messages.lock.settings.removeTitle : messages.lock.settings.groupTitle}
        closeLabel={messages.common.close}
      >
        {passwordForm === "set" && <SetPasswordForm onDone={done} />}
        {passwordForm === "remove" && <RemovePasswordForm onDone={done} />}
      </HubDialog>
      <HubDialog open={change !== null} onClose={() => setChange(null)} size="sm" title={text.reauthTitle}
        closeLabel={messages.common.close}
        footer={<>
          <HubButton variant="secondary" onClick={() => setChange(null)}>{messages.common.cancel}</HubButton>
          <HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} disabled={typed === ""} onClick={() => void confirm()}>{text.reauthAction}</HubButton>
        </>}
      >
        <form onSubmit={(event) => { event.preventDefault(); void confirm(); }}>
          <HubField label={text.passwordLabel}>
            <HubSecretField value={typed} onChange={(event) => setTyped(event.target.value)} autoComplete="current-password"
              maxLength={1024} autoFocus revealLabel={messages.lock.fields.showPassword} />
          </HubField>
        </form>
      </HubDialog>
    </SettingsGroup>
  );
}
