import { Save } from "lucide-react";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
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
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import {
  releasesCopies,
  toDraft,
  toInput,
  type ContentSettingsDraft,
} from "./contentPolicyModel";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsRow } from "./SettingsPage";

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
  const confirm = useConfirm();
  /** The question of `releasesCopies` is open: a second Enter asks nothing more. */
  const asking = useRef(false);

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
    if (settings === null || draft === null || saving || asking.current) return;
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    // Lower limits let go of copies as they are saved, and a released file comes back only from
    // someone who has it, so the person says yes first.
    if (releasesCopies(settings, draft)) {
      asking.current = true;
      const answer = await confirm({
        title: messages.settings.releaseCopiesTitle,
        description: messages.settings.releaseCopiesDetail,
        confirmLabel: messages.settings.releaseCopiesConfirm,
        tone: "danger",
        target: {
          key: "content-release-copies",
          // The page left, or a save began again meanwhile.
          isCurrent: () => actionGeneration.current === generation,
          invalidatedMessage: messages.settings.releaseCopiesChanged,
        },
      });
      asking.current = false;
      if (answer.status !== "confirmed" || actionGeneration.current !== generation) return;
    }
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

  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-contribution-title"
      scope={text.scopeContribution}
      title={text.contributionTitle}
      description={text.contributionDescription}
    >
      <p data-scope="settings-page" data-part="note" data-type="caption">
        {text.contributionBoundary}
      </p>
      {loading && settings === null && (
        <p role="status" data-scope="settings-page" data-part="loading">
          <HubSpinner size={16} />
          {messages.common.loading}
        </p>
      )}
      {errorCode !== null && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          {text.error(errorCode)}
        </SettingsResult>
      )}
      {noticeCode !== null && (
        <SettingsResult tone={noticeCode === "saved" ? "success" : "warning"}>
          {noticeCode === "saved" ? text.contributionSaved : text.contributionRefreshPending}
        </SettingsResult>
      )}
      {settings !== null && draft !== null && (
        <form data-scope="settings-contribution" data-part="form" aria-busy={saving || undefined} onSubmit={(event) => void save(event)}>
          <SettingsGroup title={text.sharingTitle}>
            {/* HubSwitch already renders its own label and description (it is
                a complete, self-labeled row by design); SettingsRow would
                only repeat that text, so it is placed directly. */}
            <HubSwitch
              checked={draft.enabled}
              disabled={saving}
              label={text.reshare}
              description={text.decision(settings.decision)}
              onCheckedChange={(checked) => setDraft({ ...draft, enabled: checked })}
            />
            <HubSwitch
              checked={draft.paused}
              disabled={saving}
              label={text.pause}
              description={text.pauseDetail}
              onCheckedChange={(checked) => setDraft({ ...draft, paused: checked })}
            />
          </SettingsGroup>

          <SettingsGroup title={text.resources}>
            <SettingsRow label={text.diskLimit} description={text.diskLimitDetail}>
              <HubNumberField
                label={text.diskLimit}
                unit={messages.common.units.gibibyteLong}
                value={draft.maxDiskGiB}
                min={0}
                max={16}
                step={0.25}
                disabled={saving}
                decrementLabel={messages.ui.numberField.decrement}
                incrementLabel={messages.ui.numberField.increment}
                onCommit={(value) => setDraft({ ...draft, maxDiskGiB: value })}
              />
            </SettingsRow>
            <SettingsRow label={text.contentLimit} description={text.contentLimitDetail}>
              <HubNumberField
                label={text.contentLimit}
                value={draft.maxContentCount}
                min={0}
                max={10_000}
                step={1}
                disabled={saving}
                decrementLabel={messages.ui.numberField.decrement}
                incrementLabel={messages.ui.numberField.increment}
                onCommit={(value) => setDraft({ ...draft, maxContentCount: value })}
              />
            </SettingsRow>
            <SettingsRow
              label={text.concurrentTransfers}
              description={text.concurrentTransfersDetail}
            >
              <HubNumberField
                label={text.concurrentTransfers}
                value={draft.maxServeConcurrency}
                min={0}
                max={64}
                step={1}
                disabled={saving}
                decrementLabel={messages.ui.numberField.decrement}
                incrementLabel={messages.ui.numberField.increment}
                onCommit={(value) => setDraft({ ...draft, maxServeConcurrency: value })}
              />
            </SettingsRow>
            <SettingsRow label={text.uploadRate} description={text.uploadRateDetail}>
              <HubNumberField
                label={text.uploadRate}
                unit={messages.common.units.mebibytesPerSecond}
                value={draft.maxUploadMiBPerSecond}
                min={0}
                max={16_384}
                step={0.25}
                disabled={saving}
                decrementLabel={messages.ui.numberField.decrement}
                incrementLabel={messages.ui.numberField.increment}
                onCommit={(value) => setDraft({ ...draft, maxUploadMiBPerSecond: value })}
              />
            </SettingsRow>
            <SettingsRow label={text.retention} description={text.retentionDetail}>
              <HubNumberField
                label={text.retention}
                unit={messages.common.units.day}
                value={draft.retentionDays}
                min={0}
                max={3_650}
                step={1}
                disabled={saving}
                decrementLabel={messages.ui.numberField.decrement}
                incrementLabel={messages.ui.numberField.increment}
                onCommit={(value) => setDraft({ ...draft, retentionDays: value })}
              />
            </SettingsRow>
          </SettingsGroup>

          <SettingsGroup title={text.conditions}>
            <SettingsRow
              label={text.network}
              description={text.networkSignal(settings.networkSignal)}
            >
              <ConditionSelect
                kind="network"
                label={text.network}
                value={draft.networkCondition}
                disabled={saving}
                onChange={(value) => setDraft({ ...draft, networkCondition: value })}
              />
            </SettingsRow>
            <SettingsRow
              label={text.battery}
              description={text.batterySignal(settings.batterySignal)}
            >
              <ConditionSelect
                kind="battery"
                label={text.battery}
                value={draft.batteryCondition}
                disabled={saving}
                onChange={(value) => setDraft({ ...draft, batteryCondition: value })}
              />
            </SettingsRow>
          </SettingsGroup>

          <SettingsGroup title={text.usageTitle}>
            <SettingsRow label={text.diskUsage}>
              <Usage
                value={formatBytes(settings.ciphertextBytes, localeTag, messages.common.units)}
                current={settings.ciphertextBytes}
                maximum={settings.maxDiskBytes}
              />
            </SettingsRow>
            <SettingsRow label={text.content}>
              <Usage
                value={String(settings.contentCount)}
                current={settings.contentCount}
                maximum={settings.maxContentCount}
              />
            </SettingsRow>
            <SettingsRow label={text.ownUsage}>
              <span data-type="body">
                {text.ownUsageValue(
                  formatBytes(settings.ownCiphertextBytes, localeTag, messages.common.units),
                  settings.ownContentCount,
                )}
              </span>
            </SettingsRow>
          </SettingsGroup>

          <footer data-scope="settings-page" data-part="actions">
            <HubButton
              variant="primary"
              type="submit"
              busy={saving}
              icon={<Save aria-hidden="true" size={16} />}
            >
              {messages.common.save}
            </HubButton>
          </footer>
        </form>
      )}
    </SettingsPage>
  );
}

/** One condition's choice, worded for the network or the battery it governs. */
function ConditionSelect({
  kind,
  label,
  value,
  disabled,
  onChange,
}: {
  kind: "network" | "battery";
  label: string;
  value: ContentConditionPolicy;
  disabled: boolean;
  onChange(value: ContentConditionPolicy): void;
}) {
  const { messages } = useI18n();
  const text = messages.settings;
  const network = kind === "network";
  const options: SelectOption[] = [
    {
      value: "require_allowed",
      label: network ? text.networkRequireAllowed : text.batteryRequireAllowed,
    },
    {
      value: "allow_unknown",
      label: network ? text.networkAllowUnknown : text.batteryAllowUnknown,
    },
    {
      value: "allow_constrained",
      label: network ? text.networkAllowConstrained : text.batteryAllowConstrained,
    },
  ];
  return (
    <HubSelect
      label={label}
      labelVisibility="hidden"
      value={value}
      onValueChange={(next) => onChange(next as ContentConditionPolicy)}
      options={options}
      placeholder={label}
      disabled={disabled}
      width="match"
    />
  );
}

function Usage({
  value,
  current,
  maximum,
}: {
  value: string;
  current: number;
  maximum: number;
}) {
  return (
    <div data-scope="settings-page" data-part="usage">
      <span data-type="body">{value}</span>
      <HubProgress value={maximum <= 0 ? undefined : Math.min(1, current / Math.max(1, maximum))} valueText={value} />
    </div>
  );
}
