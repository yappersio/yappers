import { Save } from "lucide-react";
import { ClearCacheGroup } from "./ClearCacheGroup";
import { DownloadsPanel } from "./DownloadsPanel";
import { OldDataGroup } from "./OldDataGroup";
import { StorageCompactionGroup } from "./StorageCompactionGroup";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { AutoDownloadSettings } from "./AutoDownloadSettings";
import { useLayoutEffect, useRef, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  getContentResourceSettings,
  updateContentResourceSettings,
  type ContentConditionPolicy,
  type ContentResourceSettings,
} from "../../bridge/backend";
import { formatBytes, formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { useCurrentSession, type CurrentSession } from "../../state/session/currentSession";
import { matchesSessionIdentity, nativeSessionKey } from "../../bridge/sessionBinding";
import { previewContentResourceSettings } from "../../bridge/contentResourceBridge";
import { saveContentPolicyDraft } from "./contentPolicySave";
import {
  UNLIMITED_CACHE_BYTES,
  cacheSizeChoices,
  contentDraftDirty,
  toDraft,
  toInput,
  type ContentSettingsDraft,
} from "./contentPolicyModel";
import {
  SettingsGroup,
  SettingsLoading,
  SettingsPage,
  SettingsResult,
  SettingsRow,
  SettingsSaveBar,
  SettingsTabs,
} from "./SettingsPage";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";

export function ContentContributionSection() {
  const session = useCurrentSession();
  return session === null ? null : <BoundContentContribution key={session.epoch} session={session} />;
}
function BoundContentContribution({ session }: { session: CurrentSession }) {
  const { localeTag, messages } = useI18n();
  const [settings, setSettings] = useState<ContentResourceSettings | null>(null);
  const [draft, replaceDraft] = useState<ContentSettingsDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const retryFocus = useOwnedRetryFocus(() => document.getElementById("settings-contribution-title")
    ?.closest<HTMLElement>("[data-scope='settings-page'][data-part='root']") ?? null, loading, session);
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [noticeCode, setNoticeCode] = useState<string | null>(null);
  /** Bumped when files go: the cache size and the downloads list are read again. */
  const [cacheVersion, setCacheVersion] = useState(0);
  const [listVersion, setListVersion] = useState(0);
  const loadGeneration = useRef(0);
  const pendingRead = useRef<number | null>(null);
  const actionGeneration = useRef(0);
  const confirm = useConfirm();
  /** Preview/confirmation is in flight: a second Enter asks nothing more. */
  const asking = useRef(false);
  function setDraft(value: ContentSettingsDraft) {
    actionGeneration.current += 1;
    loadGeneration.current += 1;
    asking.current = false; setChecking(false); setSaving(false);
    setNoticeCode(null); setErrorCode(null);
    replaceDraft(value);
  }

  async function loadCurrent(showLoading: boolean) {
    if (!session.current() || pendingRead.current === loadGeneration.current) return false;
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    pendingRead.current = generation;
    actionGeneration.current += 1;
    const action = actionGeneration.current;
    const current = () => loadGeneration.current === generation && actionGeneration.current === action && session.current();
    asking.current = false; setChecking(false); setSaving(false);
    if (showLoading) setLoading(true);
    try {
      const value = await getContentResourceSettings();
      if (!current()) return false;
      if (!matchesSessionIdentity(value.binding, session)) throw new Error("Content settings owner changed");
      setSettings(value);
      replaceDraft(toDraft(value));
      setErrorCode(null);
      return true;
    } catch (error) {
      if (current()) {
        setErrorCode(commandErrorCode(error));
      }
      return false;
    } finally {
      if (pendingRead.current === generation) pendingRead.current = null;
      if (current()) setLoading(false);
    }
  }

  useLayoutEffect(() => {
    void loadCurrent(true);
    return () => {
      loadGeneration.current += 1;
      actionGeneration.current += 1;
      pendingRead.current = null;
    };
  }, [session]);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (settings === null || draft === null || saving || asking.current || !session.current()) return;
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    const input = toInput(settings.policyRevision, draft, settings.binding);
    const current = () => actionGeneration.current === generation && session.current();
    asking.current = true; setChecking(true);
    setErrorCode(null);
    setNoticeCode(null);
    try {
      const updated = await saveContentPolicyDraft(input, {
        current,
        preview: previewContentResourceSettings,
        confirm: async (impact) => {
          const answer = await confirm({
            title: messages.settings.releaseCopiesTitle,
            description: messages.settings.releaseCopiesEstimate(impact.releaseCount,
              formatBytes(impact.releaseBytes, localeTag, messages.common.units)),
            confirmLabel: messages.settings.releaseCopiesConfirm,
            tone: "danger",
            target: { key: `content-release:${session.epoch}:${generation}`, isCurrent: current,
              invalidatedMessage: messages.settings.releaseCopiesChanged },
          });
          return answer.status === "confirmed";
        },
        save: async (captured) => { setSaving(true); return updateContentResourceSettings(captured); },
      });
      if (!current() || updated === null) return;
      if (nativeSessionKey(updated.binding) !== nativeSessionKey(input.binding)) throw new Error("Content save owner changed");
      setSettings(updated);
      replaceDraft(toDraft(updated));
      setNoticeCode("saved");
    } catch (error) {
      if (!current()) return;
      const code = commandErrorCode(error);
      if (code === "content_resource_policy_refresh_pending" || code === "content_resource_policy_stale") {
        setNoticeCode(code);
        await loadCurrent(false);
      } else {
        setErrorCode(code);
      }
    } finally {
      if (current()) { asking.current = false; setChecking(false); setSaving(false); }
    }
  }

  const text = messages.settings;

  return (
    <SettingsPage
      titleId="settings-contribution-title"
      title={isMobileRuntime() ? text.mobileDataStorage : text.contributionTitle}
      description={text.contributionDescription}
    >
      <SettingsTabs label={isMobileRuntime() ? text.mobileDataStorage : text.contributionTitle} tabs={[
      { id: "sharing", label: text.tabSharing, content: <>
      {loading && settings === null && errorCode === null && (
        <SettingsLoading label={messages.common.loading} />
      )}
      {errorCode !== null && settings === null && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          <span>{text.error(errorCode)}</span>
          <HubButton type="button" variant="secondary" size="sm" state={Boolean(loading) ? "busy" : "idle"}
            disabled={loading} busyLabel={messages.common.loading}
            onClick={(event) => { retryFocus(event.currentTarget); void loadCurrent(true); }}>
            {messages.common.retry}
          </HubButton>
        </SettingsResult>
      )}
      {settings !== null && draft !== null && (
        <form data-scope="settings-contribution" data-part="form" aria-busy={saving || undefined} onSubmit={(event) => void save(event)}
          className="hub-has-scope hub-scope-settings-contribution hub-has-part hub-part-form"
        >
          <SettingsGroup title={text.sharingTitle} info={<HubTermTip term="contribution" />}>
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
            <SettingsRow
              label={text.cacheSize}
              info={<HubTermTip term="cache" />}
              description={text.cacheSizeDetail(
                formatBytes(settings.ciphertextBytes, localeTag, messages.common.units),
              )}
            >
              <HubSelect
                label={text.cacheSize}
                labelVisibility="hidden"
                value={String(draft.maxDiskBytes)}
                onValueChange={(next) => setDraft({ ...draft, maxDiskBytes: Number(next) })}
                options={cacheSizeChoices(draft.maxDiskBytes).map((bytes) => ({
                  value: String(bytes),
                  label: bytes === 0 ? text.cacheSizeNone
                    : bytes === UNLIMITED_CACHE_BYTES ? text.cacheSizeUnlimited
                      : formatBytes(bytes, localeTag, messages.common.units),
                }))}
                placeholder={text.cacheSize}
                disabled={saving}
                width="match"
              />
            </SettingsRow>
            <SettingsRow wide label={text.contentLimit} description={text.contentLimitDetail}>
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
              wide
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
            <SettingsRow wide label={text.uploadRate} description={text.uploadRateDetail}>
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
          </SettingsGroup>

          <SettingsGroup title={text.conditions}>
            <SettingsRow
              wide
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
              wide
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
            <SettingsRow label={text.content}>
              <Usage
                value={formatNumber(settings.contentCount, localeTag, 0)}
                limit={formatNumber(settings.maxContentCount, localeTag, 0)}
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
            <SettingsRow label={text.receivedUsage}>
              <span data-type="body">
                {text.ownUsageValue(
                  formatBytes(settings.receivedCiphertextBytes, localeTag, messages.common.units),
                  settings.receivedContentCount,
                )}
              </span>
            </SettingsRow>
          </SettingsGroup>

          <SettingsSaveBar
            dirty={contentDraftDirty(settings, draft)}
            busy={saving || checking}
            label={messages.common.save}
            icon={<Save aria-hidden="true" size={16} />}
            onDiscard={() => setDraft(toDraft(settings))}
            feedback={errorCode !== null ? {
              id: `error:${errorCode}`,
              tone: "error",
              message: text.error(errorCode),
            } : noticeCode !== null ? {
              id: `notice:${noticeCode}`,
              tone: noticeCode === "saved" ? "success" : "warning",
              message: noticeCode === "saved" ? text.contributionSaved :
                noticeCode === "content_resource_policy_stale" ? text.contributionStale :
                  text.contributionRefreshPending,
            } : null}
          />
        </form>
      )}
      </> },
      { id: "data", label: text.tabData, content: <>
      <StorageCompactionGroup />
      <OldDataGroup />
      <AutoDownloadSettings />
      <ClearCacheGroup session={session} version={cacheVersion}
        onCleared={() => { setCacheVersion((n) => n + 1); setListVersion((n) => n + 1); }} />
      </> },
      { id: "downloads", label: text.downloadsTitle, content:
      <DownloadsPanel session={session} reloadKey={listVersion} onRemoved={() => setCacheVersion((n) => n + 1)} /> },
      ]} />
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

/** How much of a limit is used: the amount of the limit, and a bar while the limit is above 0. */
function Usage({
  value,
  limit,
  current,
  maximum,
}: {
  value: string;
  limit: string;
  current: number;
  maximum: number;
}) {
  const { messages } = useI18n();
  const reading = messages.settings.usageOfLimit(value, limit);
  return (
    <div data-scope="settings-page" data-part="usage"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-usage"
    >
      <span data-type="body">{reading}</span>
      {maximum > 0 && <HubProgress value={Math.min(1, current / maximum)} valueText={reading} />}
    </div>
  );
}
