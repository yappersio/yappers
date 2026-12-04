// Owner-approved activity status (2026-11-30), Settings > Activity. The
// master switch is off by default; the audience, hidden apps, music and
// custom entries are local to this device. The preview is exactly the value
// the backend would sign now, never the raw process list.

import { useEffect, useState } from "react";

import {
  MAX_ACTIVITY_CUSTOM_APPS,
  MAX_ACTIVITY_CUSTOM_MATCH_BYTES,
  MAX_ACTIVITY_CUSTOM_NAME_BYTES,
  type ActivityCatalogEntry,
  type ActivityEntryKind,
  type ActivitySettings,
  type ActivityShareWith,
  type ActivityStatusView,
  customActivityKey,
  type CustomActivity,
} from "../../bridge/activityStatusBridge";
import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { activityText } from "../../shared/presence/presenceActivity";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { ProfileSummary } from "../profile/ProfileSummary";
import { useScopedSpaceListOwner } from "../scopedSpaces/useScopedSpaceListOwner";
import {
  activityStatusStore,
  useActivityStatus,
} from "../activityStatus/activityStatusStore";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";

export function SettingsActivitySection({
  accountId,
  profile,
}: {
  accountId: string;
  /** The account's own profile, drawn in the preview as the card other people see. */
  profile: ProfileSnapshot | null;
}) {
  const { messages } = useI18n();
  const text = messages.presence.activitySettings;
  const phase = useActivityStatus((state) => state.phase);
  const settings = useActivityStatus((state) => state.settings);
  const pending = useActivityStatus((state) => state.pending);
  const status = useActivityStatus((state) => state.status);
  const catalog = useActivityStatus((state) => state.catalog);
  const catalogError = useActivityStatus((state) => state.catalogError);
  const errorCode = useActivityStatus((state) => state.errorCode);
  useEffect(() => {
    void activityStatusStore.getState().load();
  }, []);
  const shown = pending ?? settings;
  return (
    <SettingsPage titleId="settings-activity-title" title={text.title} description={text.description}>
      {isMobileRuntime() ? (
        <HubCallout tone="info">{text.mobileUnavailable}</HubCallout>
      ) : (
        <>
          {shown === null && phase !== "error" && (
            <HubLoading size="inline" label={messages.common.loading} />
          )}
          {shown === null && phase === "error" && (
            <SettingsResult tone="error">
              <strong>{text.loadFailedTitle}</strong> {text.loadFailed}
              <HubButton variant="secondary" size="sm" onClick={() => void activityStatusStore.getState().load()}>
                {messages.common.retry}
              </HubButton>
            </SettingsResult>
          )}
          {shown !== null && (
            <ActivitySettingsView
              accountId={accountId}
              profile={profile}
              settings={shown}
              saving={pending !== null}
              status={status}
              catalog={catalog}
              catalogError={catalogError}
              onChange={(patch) => activityStatusStore.getState().update(patch)}
              onCheck={() => void activityStatusStore.getState().checkNow()}
            />
          )}
          {errorCode !== null && (
            <SettingsResult tone="error">
              <strong>{text.saveFailedTitle}</strong> {text.saveFailed}
            </SettingsResult>
          )}
        </>
      )}
    </SettingsPage>
  );
}

export function ActivitySettingsView({
  accountId,
  profile,
  settings,
  saving,
  status,
  catalog,
  catalogError,
  onChange,
  onCheck,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  settings: ActivitySettings;
  saving: boolean;
  status: ActivityStatusView | null;
  catalog: ActivityCatalogEntry[];
  catalogError: boolean;
  onChange(patch: Partial<ActivitySettings>): void;
  onCheck(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.presence.activitySettings;
  const spaces = useScopedSpaceListOwner(accountId).spaces;
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [customOpen, setCustomOpen] = useState(false);
  const [executable, setExecutable] = useState("");
  const [name, setName] = useState("");
  const [kind, setKind] = useState<ActivityEntryKind>("playing");
  const [formError, setFormError] = useState<string | null>(null);
  const activity = status?.activity ?? null;

  const addCustom = () => {
    const trimmedExecutable = executable.trim();
    const trimmedName = name.trim();
    if (trimmedExecutable.length === 0) return setFormError(text.invalidExecutable);
    if (trimmedName.length === 0) return setFormError(text.invalidName);
    if (trimmedExecutable.length > MAX_ACTIVITY_CUSTOM_MATCH_BYTES ||
        trimmedName.length > MAX_ACTIVITY_CUSTOM_NAME_BYTES) {
      return setFormError(text.invalidTooLong);
    }
    if (settings.customApps.length >= MAX_ACTIVITY_CUSTOM_APPS) {
      return setFormError(text.tooManyApps);
    }
    const entry: CustomActivity = { name: trimmedName, kind, executable: trimmedExecutable };
    onChange({ customApps: [...settings.customApps, entry] });
    setExecutable("");
    setName("");
    setKind("playing");
    setFormError(null);
  };

  return (
    <>
      <SettingsGroup>
        <HubSwitch
          checked={settings.enabled}
          busy={saving}
          label={text.master}
          description={text.masterDescription}
          onCheckedChange={(enabled) => onChange({ enabled })}
        />
        <HubCallout tone="info">{text.privacy}</HubCallout>
      </SettingsGroup>

      {settings.enabled && (
        <SettingsGroup>
          <HubRadioGroup
            legend={text.shareWith}
            value={settings.shareWith}
            onValueChange={(value) => onChange({ shareWith: value as ActivityShareWith })}
            options={[
              { value: "everyone", label: text.everyone },
              { value: "friends", label: text.friends, description: text.friendsDescription },
              { value: "spaces", label: text.spaces },
            ]}
          />
          {settings.shareWith === "spaces" && (
            <div data-scope="activity-settings" data-part="spaces">
              {spaces.length === 0 ? (
                <p data-type="caption">{text.chooseSpaces}</p>
              ) : (
                spaces.map((space) => (
                  <HubCheckbox
                    key={space.spaceId}
                    checked={settings.spaceIds.includes(space.spaceId)}
                    label={space.name}
                    onCheckedChange={(checked) => {
                      const next = checked
                        ? [...settings.spaceIds, space.spaceId]
                        : settings.spaceIds.filter((id) => id !== space.spaceId);
                      onChange({ spaceIds: next });
                    }}
                  />
                ))
              )}
            </div>
          )}
        </SettingsGroup>
      )}

      {settings.enabled && (
        <SettingsGroup title={text.preview}>
          <HubSwitch
            checked={settings.shareMusic}
            busy={saving}
            label={text.music}
            description={text.musicDescription}
            onCheckedChange={(shareMusic) => onChange({ shareMusic })}
          />
          {/* The card other people see now: the same profile card their popover draws, with
              the activity line exactly as they read it; when it was checked and Check now are
              the card's own footer. */}
          <div data-scope="activity-settings" data-part="preview"
            className="hub-has-scope hub-scope-activity-settings hub-has-part hub-part-preview"
          >
            <p data-type="section-label" id="activity-settings-preview-label">{text.previewCardLabel}</p>
            <section data-scope="person-card" data-part="root" data-placement="popover"
              aria-labelledby="activity-settings-preview-label"
              className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
            >
              <ProfileSummary
                scope="person-card"
                accountId={accountId}
                name={profile?.displayName.trim() || messages.common.unknownPeer}
                presence="online"
                status={profile?.status ?? null}
                activity={activity === null ? null : activityText(activity, messages.presence.activity)}
                about={profile?.about ?? null}
                aboutLabel={messages.people.aboutLabel}
                banner={profile?.banner}
                bot={profile?.automated === true}
                ai={profile?.aiOperated === true}
              />
              <div data-scope="activity-settings" data-part="preview-footer"
                className="hub-has-scope hub-scope-activity-settings hub-has-part hub-part-preview-footer"
              >
                <span data-type="caption">
                  {activity === null && <>{text.previewNothing} </>}
                  {status?.checkedAtMs != null &&
                    text.lastChecked(new Intl.DateTimeFormat(localeTag, { timeStyle: "short" }).format(status.checkedAtMs))}
                </span>
                <HubButton variant="secondary" size="sm" onClick={onCheck}>
                  {text.checkNow}
                </HubButton>
              </div>
            </section>
          </div>
        </SettingsGroup>
      )}

      {settings.enabled && (
        <SettingsGroup
          title={text.hidden}
          description={catalogError ? text.loadFailed : text.hiddenDescription}
        >
          <HubDisclosure open={hiddenOpen} onOpenChange={setHiddenOpen} heavy
            trigger={`${text.hidden} (${settings.hiddenApps.length})`}>
            {catalog.map((entry) => (
              <HubSwitch
                key={entry.key}
                checked={settings.hiddenApps.includes(entry.key)}
                label={entry.name}
                onCheckedChange={(hidden) => {
                  const next = hidden
                    ? [...settings.hiddenApps, entry.key]
                    : settings.hiddenApps.filter((key) => key !== entry.key);
                  onChange({ hiddenApps: next });
                }}
              />
            ))}
            {settings.customApps.map((entry) => {
              const key = customActivityKey(entry.executable);
              return (
                <HubSwitch
                  key={key}
                  checked={settings.hiddenApps.includes(key)}
                  label={entry.name}
                  onCheckedChange={(hidden) => {
                    const next = hidden
                      ? [...settings.hiddenApps, key]
                      : settings.hiddenApps.filter((candidate) => candidate !== key);
                    onChange({ hiddenApps: next });
                  }}
                />
              );
            })}
          </HubDisclosure>
        </SettingsGroup>
      )}

      {settings.enabled && (
        <SettingsGroup title={text.custom} description={text.customDescription}>
          <HubDisclosure open={customOpen} onOpenChange={setCustomOpen}
            trigger={`${text.custom} (${settings.customApps.length})`}>
            {settings.customApps.length === 0 ? (
              <p data-type="caption">{text.customDescription}</p>
            ) : (
              settings.customApps.map((entry, index) => (
                <div key={`${entry.executable}:${index}`} data-scope="activity-settings" data-part="custom-app">
                  <span data-type="body">{entry.name}</span>
                  <span data-type="caption">{entry.executable}</span>
                  <HubButton variant="ghost" size="sm"
                    onClick={() => onChange({
                      customApps: settings.customApps.filter((_, other) => other !== index),
                    })}>
                    {text.removeApp(entry.name)}
                  </HubButton>
                </div>
              ))
            )}
            <HubTextField
              aria-label={text.customExecutable}
              placeholder={text.customExecutable}
              value={executable}
              maxLength={MAX_ACTIVITY_CUSTOM_MATCH_BYTES}
              onChange={(event) => { setExecutable(event.target.value); setFormError(null); }}
            />
            <HubTextField
              aria-label={text.customName}
              placeholder={text.customName}
              value={name}
              maxLength={MAX_ACTIVITY_CUSTOM_NAME_BYTES}
              onChange={(event) => { setName(event.target.value); setFormError(null); }}
            />
            <HubRadioGroup
              legend={text.customKind}
              orientation="horizontal"
              value={kind}
              onValueChange={(value) => setKind(value as ActivityEntryKind)}
              options={[
                { value: "playing", label: text.customPlaying },
                { value: "using", label: text.customUsing },
              ]}
            />
            {formError !== null && <HubCallout tone="warning">{formError}</HubCallout>}
            <HubButton variant="secondary" size="sm" onClick={addCustom}>
              {text.addApp}
            </HubButton>
          </HubDisclosure>
        </SettingsGroup>
      )}
    </>
  );
}
