import { Check, Plus, Trash2 } from "lucide-react";
import { useEffect, useReducer, useRef, useState, type FormEvent } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  getRelaySettings,
  listenForRelayStatus,
  MAX_CUSTOM_RELAYS,
  testRelay,
  type RelayChoice,
  type RelaySettings,
  type RelayStatus,
} from "../../bridge/relaySettingsBridge";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { AlertIcon, BusyIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import {
  applyRelayDraft,
  checkRelayUrl,
  latestRelayStatus,
  relayDraftReducer,
  relayStatusLine,
  type RelayApplyError,
  type RelayDraft,
  type RelayField,
  type RelayFieldTest,
  type RelayStatusLine,
} from "./relaySettingsModel";

/** The draft before the settings arrive; replaced by them, its field ids never reused. */
const INITIAL_DRAFT: RelayDraft = {
  choice: "default",
  fields: [{ id: 0, text: "", revision: 0, test: { kind: "idle" } }],
  nextId: 1,
};

/**
 * The settings page's network section (plan slice N1): the default relays
 * or up to three of the user's own, each testable, applied on this device,
 * with what the relays do now as the `relay-status-changed` event reports
 * it.
 */
export function SettingsNetworkSection() {
  const [settings, setSettings] = useState<RelaySettings | null>(null);
  const [status, setStatus] = useState<RelayStatus | null>(null);
  const [draft, dispatch] = useReducer(relayDraftReducer, INITIAL_DRAFT);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<RelayApplyError | null>(null);
  const [applied, setApplied] = useState(false);
  const loadGeneration = useRef(0);
  const actionGeneration = useRef(0);
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    getRelaySettings()
      .then((value) => {
        if (loadGeneration.current !== generation) return;
        setSettings(value);
        setStatus((held) => latestRelayStatus(held, value.status));
        dispatch({ type: "reset", settings: value });
        setLoadError(null);
      })
      .catch((error: unknown) => {
        if (loadGeneration.current === generation) setLoadError(commandErrorCode(error));
      })
      .finally(() => {
        if (loadGeneration.current === generation) setLoading(false);
      });
    let disposed = false;
    let unlisten: (() => void) | null = null;
    listenForRelayStatus((event) => {
      if (!disposed) setStatus((held) => latestRelayStatus(held, event.status));
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      mounted.current = false;
      loadGeneration.current += 1;
      actionGeneration.current += 1;
      unlisten?.();
    };
  }, []);

  function changed() {
    setApplyError(null);
    setApplied(false);
  }

  async function test(field: RelayField) {
    const { id, revision } = field;
    const checked = checkRelayUrl(field.text);
    if (!checked.ok) {
      dispatch({ type: "test", id, revision, test: { kind: "refused", error: checked.error } });
      return;
    }
    dispatch({ type: "test", id, revision, test: { kind: "testing" } });
    let result: RelayFieldTest;
    try {
      const answer = await testRelay(checked.url);
      result = answer.ok
        ? { kind: "connected", connectMs: answer.connectMs }
        : { kind: "failed", error: answer.error };
    } catch {
      result = { kind: "failed", error: "unavailable" };
    }
    // The reducer drops the result when the field changed or went away.
    if (mounted.current) dispatch({ type: "test", id, revision, test: result });
  }

  async function apply() {
    if (settings === null || applying) return;
    const generation = actionGeneration.current + 1;
    actionGeneration.current = generation;
    setApplying(true);
    changed();
    try {
      const outcome = await applyRelayDraft(draft);
      if (actionGeneration.current !== generation) return;
      if (outcome.kind === "applied") {
        loadGeneration.current += 1;
        setSettings(outcome.settings);
        // The answer's status may be older than an event already here.
        setStatus((held) => latestRelayStatus(held, outcome.settings.status));
        dispatch({ type: "reset", settings: outcome.settings });
        setApplied(true);
      } else {
        setApplyError(outcome.error);
      }
    } finally {
      if (actionGeneration.current === generation) setApplying(false);
    }
  }

  return (
    <NetworkSettingsView
      settings={settings}
      status={status}
      draft={draft}
      loading={loading}
      loadError={loadError}
      applying={applying}
      applyError={applyError}
      applied={applied}
      onChoose={(choice) => {
        dispatch({ type: "choose", choice });
        changed();
      }}
      onEdit={(id, text) => {
        dispatch({ type: "edit", id, text });
        changed();
      }}
      onAdd={() => {
        dispatch({ type: "add" });
        changed();
      }}
      onRemove={(id) => {
        dispatch({ type: "remove", id });
        changed();
      }}
      onTest={(field) => void test(field)}
      onApply={() => void apply()}
    />
  );
}

function statusText(
  line: RelayStatusLine,
  text: MessageCatalog["network"],
): string {
  switch (line.kind) {
    case "local_only":
      return text.statusLocalOnly;
    case "off":
      return text.statusOff;
    case "default":
      return text.statusDefault;
    case "connecting":
      return text.statusConnecting;
    case "fallback_connecting":
      return text.statusFallbackConnecting;
    case "custom":
      return text.statusCustom(line.host);
    case "fallen_back":
      return text.statusFallenBack;
  }
}

/** The section as it renders one state; see {@link SettingsNetworkSection}. */
export function NetworkSettingsView({
  settings,
  status,
  draft,
  loading,
  loadError,
  applying,
  applyError,
  applied,
  onChoose,
  onEdit,
  onAdd,
  onRemove,
  onTest,
  onApply,
}: {
  settings: RelaySettings | null;
  /** The newest relay status, by its `seq`, from the settings, a save's answer or the event. */
  status: RelayStatus | null;
  draft: RelayDraft;
  loading: boolean;
  loadError: string | null;
  applying: boolean;
  applyError: RelayApplyError | null;
  applied: boolean;
  onChoose(choice: RelayChoice): void;
  onEdit(id: number, text: string): void;
  onAdd(): void;
  onRemove(id: number): void;
  onTest(field: RelayField): void;
  onApply(): void;
}) {
  const { messages } = useI18n();
  const text = messages.network;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onApply();
  }

  return (
    <section className="settings-section" aria-labelledby="settings-network-title">
      <header>
        <span className="settings-scope">{messages.settings.scopeDevice}</span>
        <h2 id="settings-network-title">{text.title}</h2>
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
      {settings !== null && (
        <form
          className="settings-mailbox-form"
          aria-busy={applying || undefined}
          noValidate
          onSubmit={submit}
        >
          {status !== null && (
            <dl className="settings-diagnostics">
              <div>
                <dt>{text.statusLabel}</dt>
                <dd aria-live="polite">
                  {statusText(relayStatusLine(status, settings.applies), text)}
                </dd>
              </div>
            </dl>
          )}
          <p className="settings-capability-note">{text.explanation}</p>
          <fieldset className="settings-mailbox-options" disabled={applying}>
            <legend className="hub-visually-hidden">{text.choicesLabel}</legend>
            <RelayOption
              choice="default"
              draft={draft}
              label={text.defaultRelays}
              hint={text.defaultRelaysHint}
              onChoose={onChoose}
            />
            <RelayOption
              choice="custom"
              draft={draft}
              label={text.ownRelays}
              hint={text.ownRelaysHint}
              onChoose={onChoose}
            />
          </fieldset>
          {draft.choice === "custom" && (
            <div className="settings-relay-fields">
              {draft.fields.map((field, index) => (
                <RelayUrlField
                  key={field.id}
                  field={field}
                  position={index + 1}
                  removable={draft.fields.length > 1}
                  disabled={applying}
                  error={
                    applyError?.kind === "field" && applyError.entry === index
                      ? text.urlError(applyError.error)
                      : null
                  }
                  onEdit={onEdit}
                  onRemove={onRemove}
                  onTest={onTest}
                />
              ))}
              {draft.fields.length < MAX_CUSTOM_RELAYS && (
                <div>
                  <HubButton
                    type="button"
                    variant="quiet"
                    size="compact"
                    disabled={applying}
                    onClick={onAdd}
                  >
                    <Plus aria-hidden="true" size={16} />
                    {text.addRelay}
                  </HubButton>
                </div>
              )}
              {applyError?.kind === "list" && (
                <p className="settings-result settings-result-error" role="alert">
                  <AlertIcon aria-hidden="true" size={17} />
                  {text.listError(applyError.error)}
                </p>
              )}
            </div>
          )}
          {applyError?.kind === "refused" && (
            <p className="settings-result settings-result-error" role="alert">
              <AlertIcon aria-hidden="true" size={17} />
              {text.refusal(applyError.code)}
            </p>
          )}
          {applied && (
            <p className="settings-result settings-result-success" role="status">
              {text.saved}
            </p>
          )}
          <footer className="settings-section-actions">
            <HubButton variant="primary" type="submit" busy={applying}>
              {applying ? (
                <BusyIcon className="button-spinner" aria-hidden="true" size={16} />
              ) : (
                <Check aria-hidden="true" size={16} />
              )}
              {text.save}
            </HubButton>
          </footer>
        </form>
      )}
    </section>
  );
}

function RelayOption({
  choice,
  draft,
  label,
  hint,
  onChoose,
}: {
  choice: RelayChoice;
  draft: RelayDraft;
  label: string;
  hint: string;
  onChoose(choice: RelayChoice): void;
}) {
  return (
    <label className="settings-mailbox-option">
      <input
        type="radio"
        name="settings-relay-choice"
        value={choice}
        checked={draft.choice === choice}
        onChange={() => onChoose(choice)}
      />
      <span>
        <strong>{label}</strong>
        <small>{hint}</small>
      </span>
    </label>
  );
}

function RelayUrlField({
  field,
  position,
  removable,
  disabled,
  error,
  onEdit,
  onRemove,
  onTest,
}: {
  field: RelayField;
  position: number;
  removable: boolean;
  disabled: boolean;
  error: string | null;
  onEdit(id: number, text: string): void;
  onRemove(id: number): void;
  onTest(field: RelayField): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.network;
  const testing = field.test.kind === "testing";
  const outcome = testOutcome(field.test, text, localeTag);
  return (
    <div className="settings-relay-field" data-relay-field={position}>
      <HubField label={text.urlLabel(position)} error={error}>
        <input
          type="text"
          inputMode="url"
          value={field.text}
          placeholder={text.urlPlaceholder}
          spellCheck={false}
          autoComplete="off"
          disabled={disabled}
          onChange={(event) => onEdit(field.id, event.target.value)}
        />
      </HubField>
      <div className="settings-relay-actions">
        <HubButton
          type="button"
          size="compact"
          busy={testing}
          disabled={disabled}
          onClick={() => onTest(field)}
        >
          {testing && <BusyIcon className="button-spinner" aria-hidden="true" size={16} />}
          {testing ? text.testing : text.test}
        </HubButton>
        {removable && (
          <HubIconButton
            type="button"
            size="compact"
            label={text.removeRelay(position)}
            disabled={disabled}
            onClick={() => onRemove(field.id)}
          >
            <Trash2 aria-hidden="true" size={16} />
          </HubIconButton>
        )}
      </div>
      {outcome !== null && (
        <p className="settings-relay-test" data-tone={outcome.tone} role="status">
          {outcome.message}
        </p>
      )}
    </div>
  );
}

function testOutcome(
  test: RelayFieldTest,
  text: MessageCatalog["network"],
  localeTag: string,
): { tone: "success" | "error"; message: string } | null {
  switch (test.kind) {
    case "idle":
    case "testing":
      return null;
    case "connected":
      return {
        tone: "success",
        message: text.connected(formatNumber(test.connectMs, localeTag, 0)),
      };
    case "refused":
      return { tone: "error", message: text.urlError(test.error) };
    case "failed":
      return { tone: "error", message: text.testFailed(test.error) };
  }
}
