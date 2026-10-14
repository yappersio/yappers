import { useEffect } from "react";

import type { PresenceSettings } from "../../bridge/scopedPresenceBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import {
  presenceSettingsStore,
  usePresenceSettings,
  type PresenceSaveFailure,
  type PresenceSettingsPhase,
} from "./presenceSettingsStore";
import { SettingsGroup, SettingsResult } from "./SettingsPage";

/**
 * This device's presence choices, the first group of Settings > Privacy (test round 1, T29e):
 * whether it shows when the account is online, and whether it sends and shows typing. Both are
 * kept by the backend per device (`presenceSettingsStore.ts`); the group reads them when the
 * page opens.
 */
export function SettingsPresenceGroup() {
  const phase = usePresenceSettings((state) => state.phase);
  const settings = usePresenceSettings((state) => state.settings);
  const pending = usePresenceSettings((state) => state.pending);
  const saveFailure = usePresenceSettings((state) => state.saveFailure);
  const errorCode = usePresenceSettings((state) => state.errorCode);
  const saveErrorCode = usePresenceSettings((state) => state.saveErrorCode);
  useEffect(() => {
    void presenceSettingsStore.getState().load();
  }, []);
  return (
    <PresenceSettingsView
      phase={phase}
      settings={settings}
      pending={pending}
      saveFailure={saveFailure}
      errorCode={errorCode}
      saveErrorCode={saveErrorCode}
      onChange={(patch) => presenceSettingsStore.getState().update(patch)}
      onRetry={() => void presenceSettingsStore.getState().load()}
    />
  );
}

/**
 * The group as it renders one state: the two switches once the settings are read (showing the
 * choice being saved until the backend answers, its own switch busy meanwhile), a spinner while
 * they are read, a retry when they could not be, and, after a save that failed, what this device
 * does now.
 */
export function PresenceSettingsView({
  phase,
  settings,
  pending,
  saveFailure,
  errorCode,
  saveErrorCode,
  onChange,
  onRetry,
}: {
  phase: PresenceSettingsPhase;
  settings: PresenceSettings | null;
  pending: PresenceSettings | null;
  saveFailure: PresenceSaveFailure | null;
  errorCode?: string | null;
  saveErrorCode?: string | null;
  onChange(patch: Partial<PresenceSettings>): void;
  onRetry(): void;
}) {
  const { messages, locale } = useI18n();
  const text = messages.presence.settings;
  const shown = pending ?? settings;
  const saving = (field: keyof PresenceSettings) =>
    pending !== null && settings !== null && pending[field] !== settings[field];

  return (
    <>
      <SettingsGroup title={text.groupTitle} description={text.groupDescription}>
        {shown === null && phase !== "error" && (
          <p role="status" data-scope="settings-page" data-part="loading"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
          >
            <HubSpinner size={16} />
            {messages.common.loading}
          </p>
        )}
        {shown === null && phase === "error" && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            <span data-selectable="">{commandErrorMessage(locale, errorCode)}</span>
            <HubButton variant="secondary" size="sm" onClick={onRetry}>
              {messages.common.retry}
            </HubButton>
          </SettingsResult>
        )}
        {shown !== null && (
          <>
            <HubSwitch
              checked={shown.shareStatus}
              busy={saving("shareStatus")}
              label={text.shareStatus}
              description={text.shareStatusDescription}
              onCheckedChange={(shareStatus) => onChange({ shareStatus })}
            />
            <HubSwitch
              checked={shown.typingIndicators}
              busy={saving("typingIndicators")}
              label={text.typingIndicators}
              description={text.typingIndicatorsDescription}
              onCheckedChange={(typingIndicators) => onChange({ typingIndicators })}
            />
          </>
        )}
      </SettingsGroup>
      {saveFailure !== null && (
        <SettingsResult
          tone={saveFailure === "applied" ? "warning" : "error"}
          icon={<AlertIcon aria-hidden="true" size={17} />}
        >
          <span data-selectable="">{commandErrorMessage(locale, saveErrorCode)}</span>{" "}
          {saveFailure === "applied"
            ? text.saveFailedApplied
            : saveFailure === "unchanged"
              ? text.saveFailedUnchanged
              : text.saveFailedUnknown}
        </SettingsResult>
      )}
      {shown !== null && (
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
        >
          {text.hiddenNote}
        </p>
      )}
    </>
  );
}
