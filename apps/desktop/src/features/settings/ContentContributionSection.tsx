import { Save } from "lucide-react";
import { AlertIcon, BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  getContentResourceSettings,
  updateContentResourceSettings,
  type ContentConditionPolicy,
  type ContentResourceSettings,
} from "../../bridge/backend";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import {
  numberValue,
  toDraft,
  toInput,
  type ContentSettingsDraft,
} from "./contentPolicyModel";

export function ContentContributionSection() {
  const { localeTag, messages } = useI18n();
  const [settings, setSettings] = useState<ContentResourceSettings | null>(null);
  const [draft, setDraft] = useState<ContentSettingsDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [noticeCode, setNoticeCode] = useState<string | null>(null);
  const loadGeneration = useRef(0);
  const actionGeneration = useRef(0);

  async function loadCurrent(showLoading: boolean) {
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    if (showLoading) setLoading(true);
    try {
      const value = await getContentResourceSettings();
      if (loadGeneration.current !== generation) return false;
      setSettings(value);
      setDraft(toDraft(value));
      setErrorCode(null);
      return true;
    } catch (error) {
      if (loadGeneration.current === generation) {
        setErrorCode(commandErrorCode(error));
      }
      return false;
    } finally {
      if (loadGeneration.current === generation) setLoading(false);
    }
  }

  useEffect(() => {
    void loadCurrent(true);
    return () => {
      loadGeneration.current += 1;
      actionGeneration.current += 1;
    };
  }, []);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (settings === null || draft === null || saving) return;
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    setSaving(true);
    setErrorCode(null);
    setNoticeCode(null);
    try {
      const updated = await updateContentResourceSettings(
        toInput(settings.policyRevision, draft),
      );
      if (actionGeneration.current !== generation) return;
      setSettings(updated);
      setDraft(toDraft(updated));
      setNoticeCode("saved");
    } catch (error) {
      if (actionGeneration.current !== generation) return;
      const code = commandErrorCode(error);
      if (code === "content_resource_policy_refresh_pending") {
        setNoticeCode(code);
        await loadCurrent(false);
      } else {
        setErrorCode(code);
      }
    } finally {
      if (actionGeneration.current === generation) setSaving(false);
    }
  }

  return (
    <section
      className="settings-section content-contribution-section"
      aria-labelledby="settings-contribution-title"
    >
      <header>
        <span className="settings-scope">
          {messages.settings.scopeContribution}
        </span>
        <h2 id="settings-contribution-title">
          {messages.settings.contributionTitle}
        </h2>
        <p>{messages.settings.contributionDescription}</p>
      </header>
      <p className="settings-capability-note">
        {messages.settings.contributionBoundary}
      </p>
      {loading && settings === null && (
        <p role="status">
          <BusyIcon className="button-spinner" aria-hidden="true" size={17} />
          {messages.common.loading}
        </p>
      )}
      {errorCode !== null && (
        <p className="settings-result settings-result-error" role="alert">
          <AlertIcon aria-hidden="true" size={17} />
          {messages.settings.error(errorCode)}
        </p>
      )}
      {noticeCode !== null && (
        <p
          className={`settings-result ${
            noticeCode === "saved"
              ? "settings-result-success"
              : "settings-result-warning"
          }`}
          role={noticeCode === "saved" ? "status" : "alert"}
        >
          {noticeCode === "saved"
            ? messages.settings.contributionSaved
            : messages.settings.contributionRefreshPending}
        </p>
      )}
      {settings !== null && draft !== null && (
        <form
          className="content-settings-form"
          aria-busy={saving || undefined}
          onSubmit={(event) => void save(event)}
        >
          <section className="settings-toggle-section">
            <label className="settings-toggle">
              <span>
                <strong>{messages.settings.reshare}</strong>
                <small>{messages.settings.decision(settings.decision)}</small>
              </span>
              <input
                type="checkbox"
                checked={draft.enabled}
                disabled={saving}
                onChange={(event) =>
                  setDraft({ ...draft, enabled: event.target.checked })
                }
              />
            </label>
            <label className="settings-toggle">
              <span>
                <strong>{messages.settings.pause}</strong>
                <small>{messages.settings.pauseDetail}</small>
              </span>
              <input
                type="checkbox"
                checked={draft.paused}
                disabled={saving}
                onChange={(event) =>
                  setDraft({ ...draft, paused: event.target.checked })
                }
              />
            </label>
          </section>

          <section>
            <h3>{messages.settings.resources}</h3>
            <div className="settings-field-grid">
              <NumberField label={messages.settings.diskLimit} unit={messages.common.units.gibibyteLong} value={draft.maxDiskGiB} min={0} max={16} step={0.25} disabled={saving} onChange={(value) => setDraft({ ...draft, maxDiskGiB: value })} />
              <NumberField label={messages.settings.contentLimit} value={draft.maxContentCount} min={0} max={10_000} step={1} disabled={saving} onChange={(value) => setDraft({ ...draft, maxContentCount: value })} />
              <NumberField label={messages.settings.concurrentTransfers} value={draft.maxServeConcurrency} min={0} max={64} step={1} disabled={saving} onChange={(value) => setDraft({ ...draft, maxServeConcurrency: value })} />
              <NumberField label={messages.settings.uploadRate} unit={messages.common.units.mebibytesPerSecond} value={draft.maxUploadMiBPerSecond} min={0} max={16_384} step={0.25} disabled={saving} onChange={(value) => setDraft({ ...draft, maxUploadMiBPerSecond: value })} />
              <NumberField label={messages.settings.retention} unit={messages.common.units.day} value={draft.retentionDays} min={0} max={3_650} step={1} disabled={saving} onChange={(value) => setDraft({ ...draft, retentionDays: value })} />
            </div>
          </section>

          <section>
            <h3>{messages.settings.conditions}</h3>
            <ConditionField label={messages.settings.network} signal={messages.settings.signal(settings.networkSignal)} value={draft.networkCondition} disabled={saving} onChange={(value) => setDraft({ ...draft, networkCondition: value })} />
            <ConditionField label={messages.settings.battery} signal={messages.settings.signal(settings.batterySignal)} value={draft.batteryCondition} disabled={saving} onChange={(value) => setDraft({ ...draft, batteryCondition: value })} />
          </section>

          <dl className="settings-usage">
            <Usage
              label={messages.settings.diskUsage}
              value={formatBytes(settings.ciphertextBytes, localeTag, messages.common.units)}
              current={settings.ciphertextBytes}
              maximum={settings.maxDiskBytes}
            />
            <Usage
              label={messages.settings.content}
              value={String(settings.contentCount)}
              current={settings.contentCount}
              maximum={settings.maxContentCount}
            />
          </dl>

          <footer className="settings-section-actions">
            <HubButton variant="primary" type="submit" busy={saving}>
              {saving ? (
                <BusyIcon className="button-spinner" aria-hidden="true" size={16} />
              ) : (
                <Save aria-hidden="true" size={16} />
              )}
              {messages.common.save}
            </HubButton>
          </footer>
        </form>
      )}
    </section>
  );
}

function NumberField({
  label,
  unit,
  value,
  min,
  max,
  step,
  disabled,
  onChange,
}: {
  label: string;
  unit?: string;
  value: number;
  min: number;
  max: number;
  step: number;
  disabled: boolean;
  onChange(value: number): void;
}) {
  return (
    <label className="settings-number-field">
      <span>{label}</span>
      <span className="settings-number-input">
        <input type="number" value={value} min={min} max={max} step={step} disabled={disabled} onChange={(event) => onChange(numberValue(event.target.value, min, max))} />
        {unit !== undefined && <small>{unit}</small>}
      </span>
    </label>
  );
}

function ConditionField({
  label,
  signal,
  value,
  disabled,
  onChange,
}: {
  label: string;
  signal: string;
  value: ContentConditionPolicy;
  disabled: boolean;
  onChange(value: ContentConditionPolicy): void;
}) {
  const { messages } = useI18n();
  return (
    <label className="settings-condition-field">
      <span>
        <strong>{label}</strong>
        <small>{signal}</small>
      </span>
      <select value={value} disabled={disabled} onChange={(event) => onChange(event.target.value as ContentConditionPolicy)}>
        <option value="require_allowed">{messages.settings.requireAllowed}</option>
        <option value="allow_unknown">{messages.settings.allowUnknown}</option>
        <option value="allow_constrained">{messages.settings.allowConstrained}</option>
      </select>
    </label>
  );
}

function Usage({
  label,
  value,
  current,
  maximum,
}: {
  label: string;
  value: string;
  current: number;
  maximum: number;
}) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>{value}</dd>
      <progress value={current} max={Math.max(1, maximum)} />
    </div>
  );
}
