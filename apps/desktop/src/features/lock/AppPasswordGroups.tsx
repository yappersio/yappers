// Settings > Privacy > App password (test round 1, T30; Telegram Desktop's local passcode is the
// model). Without a password: one group that sets it (twice, with a strength hint and a plain
// warning that a forgotten password means restoring from the recovery words). With one: the lock
// button and the idle timeout, a group that changes it (current, then new twice) and a group that
// removes it (current, then the shared confirm). One line says what the lock protects and what it
// does not; another that the password is this device's only.
//
// The password is a fact of this device (the status the backend reports), so these groups follow
// the app lock store and change as it does -- a set or a removal that lands from anywhere.

import { Lock } from "lucide-react";
import { useState } from "react";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { SettingsGroup, SettingsResult, SettingsRow } from "../settings/SettingsPage";
import { useAppLockStore } from "./appLockStore";
import { ChangePasswordForm, RemovePasswordForm, SetPasswordForm } from "./appPasswordForms";
import { IDLE_LOCK_MINUTES, isIdleLockMinutes, type IdleLockMinutes } from "./lockModel";
import { lockPreferencesStore, useLockPreferences } from "./lockPreferences";
import { lockNow } from "./lockRuntime";
import { isAndroidRuntime, isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { platformLockCopy } from "./lockCopy";

export interface AppPasswordViewProps {
  /** The device's lock; `null` before it is known. */
  status: AppLockStatus | null;
  idleMinutes: IdleLockMinutes;
  /** The idle choice could not be saved: it applies until Hub restarts. */
  idleSaveFailed: boolean;
  /** What the last set, change or removal earned, shown above the groups. */
  notice: string | null;
  onNotice(message: string | null): void;
  onLock(): void;
  onIdleChange(minutes: IdleLockMinutes): void;
}

export function AppPasswordView({
  status,
  idleMinutes,
  idleSaveFailed,
  notice,
  onNotice,
  onLock,
  onIdleChange,
}: AppPasswordViewProps) {
  const { messages } = useI18n();
  const text = platformLockCopy(messages.lock);
  const mobile = isMobileRuntime();

  if (status === null) {
    return (
      <SettingsGroup title={text.settings.groupTitle}>
        <p role="status" data-scope="settings-page" data-part="loading"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
        >
          <HubSpinner size={16} />
          {messages.common.loading}
        </p>
      </SettingsGroup>
    );
  }
  const done = notice === null ? null : <SettingsResult tone="success">{notice}</SettingsResult>;

  if (!status.passwordSet) {
    return (
      <>
        {done}
        <SettingsGroup
          title={text.settings.groupTitle}
          description={text.settings.groupDescriptionOff}
        >
          <HubCallout tone="warning" title={text.fields.forgotTitle}>
            {text.fields.forgot}
          </HubCallout>
          <SetPasswordForm onDone={onNotice} />
          <p data-scope="settings-page" data-part="note" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
          >
            {text.fields.deviceOnly}
          </p>
        </SettingsGroup>
      </>
    );
  }

  const options: SelectOption[] = IDLE_LOCK_MINUTES.map((value) => ({
    value: String(value),
    label: text.settings.idleOption(value),
  }));
  return (
    <>
      {done}
      <SettingsGroup title={text.settings.groupTitle} description={text.settings.groupDescriptionOn}>
        <SettingsRow label={text.lockNow}>
          <HubButton
            icon={<Lock aria-hidden="true" size={16} />}
            onClick={() => {
              onNotice(null);
              onLock();
            }}
          >
            {text.settings.lockNowAction}
          </HubButton>
        </SettingsRow>
        <SettingsRow label={text.settings.idleLabel} description={text.settings.idleDescription}>
          <HubSelect
            label={text.settings.idleLabel}
            labelVisibility="hidden"
            value={String(idleMinutes)}
            options={options}
            placeholder={text.settings.idleLabel}
            onValueChange={(value) => {
              const next = Number(value);
              if (isIdleLockMinutes(next)) onIdleChange(next);
            }}
          />
        </SettingsRow>
        {idleSaveFailed && (
          <SettingsResult tone="warning">{text.settings.idleSaveFailed}</SettingsResult>
        )}
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
        >
          {text.settings.protects}
        </p>
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
        >
          {text.fields.deviceOnly}
        </p>
      </SettingsGroup>
      {mobile && !isAndroidRuntime() ? (
        <SettingsResult tone="warning">{messages.onboarding.mobilePasswordLater}</SettingsResult>
      ) : (
        <>
          <SettingsGroup title={text.settings.changeTitle}>
            <ChangePasswordForm onDone={onNotice} />
          </SettingsGroup>
          <SettingsGroup
            title={text.settings.removeTitle}
            description={text.settings.removeDescription}
          >
            <RemovePasswordForm onDone={onNotice} />
          </SettingsGroup>
        </>
      )}
    </>
  );
}

/** The groups on the real device: its status, its idle choice, and the flows that change them. */
export function AppPasswordGroups() {
  const status = useAppLockStore((state) => state.status);
  const idleMinutes = useLockPreferences((state) => state.preferences.idleMinutes);
  const idleSaveFailed = useLockPreferences((state) => state.saveFailed);
  const [notice, setNotice] = useState<string | null>(null);
  return (
    <AppPasswordView
      status={status}
      idleMinutes={idleMinutes}
      idleSaveFailed={idleSaveFailed}
      notice={notice}
      onNotice={setNotice}
      onLock={() => void lockNow()}
      onIdleChange={(minutes) => lockPreferencesStore.getState().setIdleMinutes(minutes)}
    />
  );
}
