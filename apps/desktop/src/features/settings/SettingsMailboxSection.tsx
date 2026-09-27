import { Check } from "lucide-react";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  getMailboxSettings,
  type MailboxChoice,
  type MailboxSettings,
} from "../../bridge/mailboxSettingsBridge";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup, type HubRadioOption } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import {
  applyMailboxDraft,
  toMailboxDraft,
  type MailboxDraft,
  type MailboxRouteTextError,
} from "./mailboxSettingsModel";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";

/** Why the last apply did not take: a malformed custom route, never sent, or the backend's refusal code. */
export type MailboxApplyError =
  | { kind: "invalid"; error: MailboxRouteTextError }
  | { kind: "refused"; code: string };

/**
 * The settings page's mailbox section (plan slice M07i, owner decision 58):
 * the operator's mailbox, this device's own, or a custom one, applied on
 * this device, with what the account's HubCard names now and why that
 * differs from the choice.
 */
export function SettingsMailboxSection() {
  const [settings, setSettings] = useState<MailboxSettings | null>(null);
  const [draft, setDraft] = useState<MailboxDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<MailboxApplyError | null>(null);
  const [applied, setApplied] = useState(false);
  const loadGeneration = useRef(0);
  const actionGeneration = useRef(0);

  async function loadCurrent(resetDraft: boolean) {
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    try {
      const value = await getMailboxSettings();
      if (loadGeneration.current !== generation) return;
      setSettings(value);
      if (resetDraft) setDraft(toMailboxDraft(value));
      setLoadError(null);
    } catch (error) {
      if (loadGeneration.current === generation) setLoadError(commandErrorCode(error));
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

  async function apply() {
    if (draft === null || applying) return;
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    setApplying(true);
    setApplyError(null);
    setApplied(false);
    try {
      const outcome = await applyMailboxDraft(draft);
      if (actionGeneration.current !== generation) return;
      switch (outcome.kind) {
        case "applied":
          loadGeneration.current += 1;
          setSettings(outcome.settings);
          setDraft(toMailboxDraft(outcome.settings));
          setApplied(true);
          break;
        case "invalid":
          setApplyError(outcome);
          break;
        case "refused":
          setApplyError(outcome);
          // The refusal's grace end and what is in use come fresh; the
          // draft stays as the user left it.
          await loadCurrent(false);
          break;
      }
    } finally {
      if (actionGeneration.current === generation) setApplying(false);
    }
  }

  return (
    <MailboxSettingsView
      settings={settings}
      draft={draft}
      loading={loading}
      loadError={loadError}
      applying={applying}
      applyError={applyError}
      applied={applied}
      onDraft={(next) => {
        setDraft(next);
        setApplyError(null);
        setApplied(false);
      }}
      onApply={() => void apply()}
    />
  );
}

/** The section as it renders one state; see {@link SettingsMailboxSection}. */
export function MailboxSettingsView({
  settings,
  draft,
  loading,
  loadError,
  applying,
  applyError,
  applied,
  onDraft,
  onApply,
}: {
  settings: MailboxSettings | null;
  draft: MailboxDraft | null;
  loading: boolean;
  loadError: string | null;
  applying: boolean;
  applyError: MailboxApplyError | null;
  applied: boolean;
  onDraft(draft: MailboxDraft): void;
  onApply(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.mailbox;
  const graceEnds =
    settings === null || settings.graceEndsAtMs === null
      ? null
      : formatDateTime(settings.graceEndsAtMs, localeTag);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onApply();
  }

  const options: HubRadioOption[] = settings === null ? [] : [
    {
      value: "operator",
      label: (
        <>
          {text.operator}
          <HubBadge kind="label" tone="positive" value={text.recommended} />
          <HubVisuallyHidden> ({text.recommended})</HubVisuallyHidden>
        </>
      ),
      description: settings.operatorAvailable ? text.operatorHint : text.operatorUnavailable,
      disabled: !settings.operatorAvailable,
    },
    { value: "this_device", label: text.thisDevice, description: text.thisDeviceHint },
    { value: "custom", label: text.custom, description: text.customHint },
  ];

  return (
    <SettingsPage
      titleId="settings-mailbox-title"
      scope={messages.settings.scopeDevice}
      title={text.title}
      description={text.description}
    >
      {loading && settings === null && (
        <p role="status" data-scope="settings-page" data-part="loading">
          <HubSpinner size={16} />
          {messages.common.loading}
        </p>
      )}
      {loadError !== null && settings === null && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          {text.loadError}
        </SettingsResult>
      )}
      {settings !== null && draft !== null && (
        <form
          data-scope="settings-mailbox" data-part="form"
          aria-busy={applying || undefined}
          onSubmit={submit}
        >
          <dl data-scope="settings-page" data-part="diagnostics">
            <div>
              <dt>{text.inUse}</dt>
              <dd>
                {settings.effective === null || settings.effectiveEndpointId === null
                  ? text.notSetUp
                  : text.effective(settings.effective, shortId(settings.effectiveEndpointId))}
              </dd>
            </div>
          </dl>
          {settings.fallbackReason !== null && (
            <SettingsResult tone="warning">{text.fallback(settings.fallbackReason)}</SettingsResult>
          )}
          {graceEnds !== null && (
            <p data-scope="settings-page" data-part="note" data-type="caption">
              {text.graceEnds(graceEnds)}
            </p>
          )}
          <SettingsGroup>
            <HubRadioGroup
              legend={text.choicesLabel}
              options={options}
              value={draft.choice}
              disabled={applying}
              onValueChange={(value) => onDraft({ ...draft, choice: value as MailboxChoice })}
            />
          </SettingsGroup>
          {draft.choice === "custom" && (
            <SettingsGroup>
              <HubField
                label={text.routeLabel}
                hint={text.routeHint}
                error={applyError?.kind === "invalid" ? text.routeError(applyError.error) : null}
              >
                <textarea
                  data-scope="settings-mailbox"
                  data-part="route"
                  value={draft.customText}
                  rows={7}
                  spellCheck={false}
                  autoComplete="off"
                  disabled={applying}
                  onChange={(event) => onDraft({ ...draft, customText: event.target.value })}
                />
              </HubField>
            </SettingsGroup>
          )}
          {applyError?.kind === "refused" && (
            <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
              {text.refusal(applyError.code, graceEnds)}
            </SettingsResult>
          )}
          {applied && <SettingsResult tone="success">{text.applied}</SettingsResult>}
          <footer data-scope="settings-page" data-part="actions">
            <HubButton
              variant="primary"
              type="submit"
              busy={applying}
              icon={<Check aria-hidden="true" size={16} />}
            >
              {text.apply}
            </HubButton>
          </footer>
        </form>
      )}
    </SettingsPage>
  );
}
