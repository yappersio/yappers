import { Check, Plus, Trash2 } from "lucide-react";
import { useEffect, useReducer, useRef, useState, type FormEvent, type ReactNode } from "react";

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
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup, type HubRadioOption } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { applyBehindRestartWarning, singleFlight, useNetworkRestartGuard } from "./networkRestart";
import {
  applyRelayDraft,
  BUNDLED_RELAY_HOST,
  checkRelayUrl,
  latestRelayStatus,
  relayDraftChanges,
  relayDraftDirty,
  relayDraftDropsCustom,
  relayDraftReducer,
  relayStatusLine,
  relayStatusTone,
  type RelayApplyError,
  type RelayDraft,
  type RelayField,
  type RelayFieldTest,
  type RelayStatusLine,
} from "./relaySettingsModel";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsSaveBar } from "./SettingsPage";
import { SettingsServerLinkGroup } from "./SettingsServerLinkGroup";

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
 * it. A changed choice restarts a running network, so the person is warned
 * first (test round 1, T39; see `networkRestart.ts`). Below it, "Add your
 * server" takes a self-hosted server's link, its relays and mailbox at once
 * (`SettingsServerLinkGroup.tsx`).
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
  const readBusy = useRef(false);
  const actionGeneration = useRef(0);
  const mounted = useRef(false);
  /** An apply is under way, a question to the person included: a second click starts nothing. */
  const [once] = useState(singleFlight);
  const guard = useNetworkRestartGuard();
  const confirm = useConfirm();
  const { messages } = useI18n();

  async function loadCurrent() {
    if (readBusy.current || !mounted.current) return;
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    readBusy.current = true;
    setLoading(true);
    try {
      const value = await getRelaySettings();
      if (!mounted.current || loadGeneration.current !== generation) return;
      setSettings(value);
      setStatus((held) => latestRelayStatus(held, value.status));
      dispatch({ type: "reset", settings: value });
      setLoadError(null);
    } catch (error) {
      if (mounted.current && loadGeneration.current === generation) {
        setLoadError(commandErrorCode(error));
      }
    } finally {
      if (mounted.current && loadGeneration.current === generation) {
        readBusy.current = false;
        setLoading(false);
      }
    }
  }

  useEffect(() => {
    mounted.current = true;
    void loadCurrent();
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
      readBusy.current = false;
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
    } catch (error) {
      result = { kind: "failed", error: "unavailable", code: commandErrorCode(error) };
    }
    // The reducer drops the result when the field changed or went away.
    if (mounted.current) dispatch({ type: "test", id, revision, test: result });
  }

  async function apply() {
    if (settings === null) return;
    await once(async () => {
      const generation = actionGeneration.current + 1;
      actionGeneration.current = generation;
      const current = () => actionGeneration.current === generation;
      if (relayDraftDropsCustom(draft, settings)) {
        const answer = await confirm({
          title: messages.network.dropCustomTitle,
          description: messages.network.dropCustomDescription,
          confirmLabel: messages.network.dropCustomConfirm,
          tone: "danger",
        });
        if (answer.status !== "confirmed" || !current()) return;
      }
      const guarded = await applyBehindRestartWarning(
        guard,
        settings.applies && relayDraftChanges(draft, settings),
        current,
        async () => {
          setApplying(true);
          changed();
          try {
            return await applyRelayDraft(draft);
          } finally {
            if (current()) setApplying(false);
          }
        },
      );
      if (guarded.status !== "done" || !current()) return;
      const outcome = guarded.value;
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
    });
  }

  return (
    <NetworkSettingsView
      serverLink={settings === null ? null : (
        <SettingsServerLinkGroup
          applies={settings.applies}
          onApplied={(relays) => {
            // As a save's answer: newer than any read under way.
            loadGeneration.current += 1;
            setSettings(relays);
            setStatus((held) => latestRelayStatus(held, relays.status));
            dispatch({ type: "reset", settings: relays });
            changed();
          }}
        />
      )}
      settings={settings}
      status={status}
      draft={draft}
      dirty={settings !== null && relayDraftDirty(draft, settings)}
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
      onRetry={() => void loadCurrent()}
      onDiscard={() => {
        if (settings === null) return;
        dispatch({ type: "reset", settings });
        changed();
      }}
    />
  );
}

function statusText(line: RelayStatusLine, text: MessageCatalog["network"]): string {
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
  dirty,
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
  onRetry,
  onDiscard,
  serverLink = null,
}: {
  settings: RelaySettings | null;
  /** The newest relay status, by its `seq`, from the settings, a save's answer or the event. */
  status: RelayStatus | null;
  draft: RelayDraft;
  /** The draft differs from the settings: Save has something to do. */
  dirty: boolean;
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
  onRetry(): void;
  /** Returns the draft to the saved relays. */
  onDiscard(): void;
  /** "Add your server", below the relays once they loaded. */
  serverLink?: ReactNode;
}) {
  const { messages } = useI18n();
  const text = messages.network;
  const retryFocus = useOwnedRetryFocus(() => document.getElementById("settings-network-title")
    ?.closest<HTMLElement>("[data-scope='settings-page'][data-part='root']") ?? null, loading);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onApply();
  }

  const options: HubRadioOption[] = [
    {
      value: "default",
      label: text.defaultRelays,
      description: text.defaultRelaysHint(BUNDLED_RELAY_HOST),
    },
    { value: "custom", label: text.ownRelays, description: text.ownRelaysHint },
  ];

  return (
    <SettingsPage
      titleId="settings-network-title"
      scope={messages.settings.scopeDevice}
      title={text.title}
      description={text.description}
    >
      {loading && settings === null && loadError === null && (
        <p role="status" data-scope="settings-page" data-part="loading"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
        >
          <HubSpinner size={16} />
          {messages.common.loading}
        </p>
      )}
      {loadError !== null && settings === null && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          <span data-selectable="">{text.refusal(loadError)}</span>
          <HubButton type="button" variant="secondary" size="sm" busy={loading}
            disabled={loading} busyLabel={messages.common.loading}
            onClick={(event) => { retryFocus(event.currentTarget); onRetry(); }}>
            {messages.common.retry}
          </HubButton>
        </SettingsResult>
      )}
      {settings !== null && (
        <form data-scope="settings-network" data-part="form" aria-busy={applying || undefined} onSubmit={submit}
          className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-form"
        >
          {status !== null && (
            <RelayStatusRow
              line={relayStatusLine(status, settings.applies)}
              applying={applying}
              text={text}
            />
          )}
          <p data-scope="settings-page" data-part="note" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
          >
            {text.explanation}
          </p>
          <SettingsGroup>
            <HubRadioGroup
              legend={text.choicesLabel}
              options={options}
              value={draft.choice}
              disabled={applying}
              onValueChange={(value) => onChoose(value as RelayChoice)}
            />
          </SettingsGroup>
          {draft.choice === "custom" && (
            <SettingsGroup title={text.ownRelays}>
              <div data-scope="settings-network" data-part="fields"
                className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-fields"
              >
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
                  <HubButton type="button" variant="quiet" size="compact" disabled={applying} onClick={onAdd}>
                    <Plus aria-hidden="true" size={16} />
                    {text.addRelay}
                  </HubButton>
                )}
                {applyError?.kind === "list" && (
                  <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
                    {text.listError(applyError.error)}
                  </SettingsResult>
                )}
              </div>
            </SettingsGroup>
          )}
          <SettingsSaveBar
            dirty={dirty}
            busy={applying}
            label={text.save}
            icon={<Check aria-hidden="true" size={16} />}
            onDiscard={onDiscard}
            feedback={applyError?.kind === "refused" ? {
              id: `refused:${applyError.code}`,
              tone: "error",
              message: text.refusal(applyError.code),
            } : applied ? {
              id: "applied",
              tone: "success",
              message: text.saved,
            } : null}
          />
        </form>
      )}
      {settings !== null && serverLink}
    </SettingsPage>
  );
}

/** What the relays do now, its dot toned by it; while a choice applies, that it is applying. */
function RelayStatusRow({
  line,
  applying,
  text,
}: {
  line: RelayStatusLine;
  applying: boolean;
  text: MessageCatalog["network"];
}) {
  return (
    <p data-scope="settings-network" data-part="status" aria-live="polite"
      data-tone={applying ? "busy" : relayStatusTone(line)}
      className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-status"
    >
      <span data-scope="settings-network" data-part="status-dot" aria-hidden="true"
        className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-status-dot"
      />
      {applying ? text.statusApplying : statusText(line, text)}
    </p>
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
  // A refused address is the field's own fault: it shows once, as the field's error.
  const fieldError =
    error ?? (field.test.kind === "refused" ? text.urlError(field.test.error) : null);
  return (
    <div data-scope="settings-network" data-part="field" data-relay-field={position}
      className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-field"
    >
      <HubField label={text.urlLabel(position)} error={fieldError}>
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
      <div data-scope="settings-network" data-part="field-actions"
        className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-field-actions"
      >
        <HubButton type="button" size="compact" busy={testing} disabled={disabled} onClick={() => onTest(field)}>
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
        <p data-scope="settings-network" data-part="field-test" data-tone={outcome.tone} role="status"
          className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-field-test"
        >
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
    case "refused":
      return null;
    case "connected":
      return { tone: "success", message: text.connected(formatNumber(test.connectMs, localeTag, 0)) };
    case "failed":
      return { tone: "error", message: text.testFailed(test.error, test.code) };
  }
}
