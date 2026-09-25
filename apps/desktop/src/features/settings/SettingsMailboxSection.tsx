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
import { AlertIcon, BusyIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import {
  applyMailboxDraft,
  toMailboxDraft,
  type MailboxDraft,
  type MailboxRouteTextError,
} from "./mailboxSettingsModel";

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

  return (
    <section className="settings-section" aria-labelledby="settings-mailbox-title">
      <header>
        <span className="settings-scope">{messages.settings.scopeDevice}</span>
        <h2 id="settings-mailbox-title">{text.title}</h2>
        <p>{text.description}</p>
      </header>
      {loading && settings === null && (
        <p role="status">
          <BusyIcon className="button-spinner" aria-hidden="true" size={17} />
          {messages.common.loading}
        </p>
      )}
      {loadError !== null && settings === null && (
        <p className="settings-result settings-result-error" role="alert">
          <AlertIcon aria-hidden="true" size={17} />
          {text.loadError}
        </p>
      )}
      {settings !== null && draft !== null && (
        <form
          className="settings-mailbox-form"
          aria-busy={applying || undefined}
          onSubmit={submit}
        >
          <dl className="settings-diagnostics">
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
            <p className="settings-result settings-result-warning" role="status">
              {text.fallback(settings.fallbackReason)}
            </p>
          )}
          {graceEnds !== null && (
            <p className="settings-capability-note">{text.graceEnds(graceEnds)}</p>
          )}
          <fieldset className="settings-mailbox-options" disabled={applying}>
            <legend className="hub-visually-hidden">{text.choicesLabel}</legend>
            <MailboxOption
              choice="operator"
              draft={draft}
              label={text.operator}
              badge={text.recommended}
              hint={settings.operatorAvailable ? text.operatorHint : text.operatorUnavailable}
              disabled={!settings.operatorAvailable}
              onDraft={onDraft}
            />
            <MailboxOption
              choice="this_device"
              draft={draft}
              label={text.thisDevice}
              hint={text.thisDeviceHint}
              disabled={false}
              onDraft={onDraft}
            />
            <MailboxOption
              choice="custom"
              draft={draft}
              label={text.custom}
              hint={text.customHint}
              disabled={false}
              onDraft={onDraft}
            />
          </fieldset>
          {draft.choice === "custom" && (
            <HubField
              label={text.routeLabel}
              hint={text.routeHint}
              error={applyError?.kind === "invalid" ? text.routeError(applyError.error) : null}
            >
              <textarea
                className="settings-mailbox-route"
                value={draft.customText}
                rows={7}
                spellCheck={false}
                autoComplete="off"
                disabled={applying}
                onChange={(event) => onDraft({ ...draft, customText: event.target.value })}
              />
            </HubField>
          )}
          {applyError?.kind === "refused" && (
            <p className="settings-result settings-result-error" role="alert">
              <AlertIcon aria-hidden="true" size={17} />
              {text.refusal(applyError.code, graceEnds)}
            </p>
          )}
          {applied && (
            <p className="settings-result settings-result-success" role="status">
              {text.applied}
            </p>
          )}
          <footer className="settings-section-actions">
            <HubButton variant="primary" type="submit" busy={applying}>
              {applying ? (
                <BusyIcon className="button-spinner" aria-hidden="true" size={16} />
              ) : (
                <Check aria-hidden="true" size={16} />
              )}
              {text.apply}
            </HubButton>
          </footer>
        </form>
      )}
    </section>
  );
}

function MailboxOption({
  choice,
  draft,
  label,
  badge,
  hint,
  disabled,
  onDraft,
}: {
  choice: MailboxChoice;
  draft: MailboxDraft;
  label: string;
  badge?: string;
  hint: string;
  disabled: boolean;
  onDraft(draft: MailboxDraft): void;
}) {
  return (
    <label className="settings-mailbox-option" data-disabled={disabled || undefined}>
      <input
        type="radio"
        name="settings-mailbox-choice"
        value={choice}
        checked={draft.choice === choice}
        disabled={disabled}
        onChange={() => onDraft({ ...draft, choice })}
      />
      <span>
        <strong>
          {label}
          {badge !== undefined && <small className="settings-mailbox-badge">{badge}</small>}
        </strong>
        <small>{hint}</small>
      </span>
    </label>
  );
}
