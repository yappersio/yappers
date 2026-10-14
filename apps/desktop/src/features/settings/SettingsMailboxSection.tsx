import { Check } from "lucide-react";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  getMailboxSettings,
  type MailboxChoice,
  type MailboxSettings,
} from "../../bridge/mailboxSettingsBridge";
import { formatDateTime, formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { shortId } from "../../shared/format/shortId";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup, type HubRadioOption } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import {
  applyMailboxDraft,
  IDLE_ROUTE_TEST,
  mailboxDraftDirty,
  mailboxSettingInput,
  routeTestFor,
  testMailboxRouteText,
  toMailboxDraft,
  type MailboxDraft,
  type MailboxRouteTest,
  type MailboxRouteTextError,
} from "./mailboxSettingsModel";
import { applyBehindRestartWarning, singleFlight, useNetworkRestartGuard } from "./networkRestart";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsSaveBar } from "./SettingsPage";

/** Why the last apply did not take: a malformed custom route, never sent, or the backend's refusal code. */
export type MailboxApplyError =
  | { kind: "invalid"; error: MailboxRouteTextError }
  | { kind: "refused"; code: string };

/**
 * The settings page's mailbox section (plan slice M07i, owner decision 58): the operator's
 * mailbox, this device's own, or a custom one, applied on this device, with what the account's
 * HubCard names now and why that differs from the choice. A custom route can be tested before it
 * is applied, and applying is checked again by the backend, which refuses a route that does not
 * answer. While the network runs, applying restarts it, so the person is warned first (test round
 * 1, T39; see `networkRestart.ts`).
 */
export function SettingsMailboxSection() {
  const [settings, setSettings] = useState<MailboxSettings | null>(null);
  const [draft, setDraft] = useState<MailboxDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<MailboxApplyError | null>(null);
  const [applied, setApplied] = useState(false);
  const [routeTest, setRouteTest] = useState<MailboxRouteTest>(IDLE_ROUTE_TEST);
  const loadGeneration = useRef(0);
  const readBusy = useRef(false);
  const actionGeneration = useRef(0);
  const mounted = useRef(false);
  /** An apply is under way, a question to the person included: a second click starts nothing. */
  const [once] = useState(singleFlight);
  const guard = useNetworkRestartGuard();

  async function loadCurrent(resetDraft: boolean) {
    if (readBusy.current || !mounted.current) return;
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    readBusy.current = true;
    if (resetDraft) setLoading(true);
    try {
      const value = await getMailboxSettings();
      if (!mounted.current || loadGeneration.current !== generation) return;
      setSettings(value);
      if (resetDraft) setDraft(toMailboxDraft(value));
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
    void loadCurrent(true);
    return () => {
      mounted.current = false;
      readBusy.current = false;
      loadGeneration.current += 1;
      actionGeneration.current += 1;
    };
  }, []);

  async function test() {
    if (draft === null || routeTestFor(routeTest, draft.customText).kind === "testing") return;
    const { customText } = draft;
    setRouteTest({ kind: "testing", text: customText });
    const result = await testMailboxRouteText(customText);
    if (mounted.current) setRouteTest(result);
  }

  async function apply() {
    if (draft === null) return;
    await once(async () => {
      const generation = actionGeneration.current + 1;
      actionGeneration.current = generation;
      const current = () => actionGeneration.current === generation;
      const guarded = await applyBehindRestartWarning(
        guard,
        mailboxSettingInput(draft).ok,
        current,
        async () => {
          setApplying(true);
          setApplyError(null);
          setApplied(false);
          try {
            return await applyMailboxDraft(draft);
          } finally {
            if (current()) setApplying(false);
          }
        },
      );
      if (guarded.status !== "done" || !current()) return;
      const outcome = guarded.value;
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
    });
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
      routeTest={routeTest}
      onDraft={(next) => {
        setDraft(next);
        setApplyError(null);
        setApplied(false);
      }}
      onTest={() => void test()}
      onApply={() => void apply()}
      onRetry={() => void loadCurrent(true)}
      onDiscard={() => {
        if (settings === null) return;
        setDraft(toMailboxDraft(settings));
        setApplyError(null);
        setApplied(false);
      }}
    />
  );
}

function testOutcome(
  test: MailboxRouteTest,
  text: MessageCatalog["mailbox"],
  localeTag: string,
): { tone: "success" | "error"; message: string } | null {
  switch (test.kind) {
    case "idle":
    case "testing":
      return null;
    case "connected":
      return {
        tone: "success",
        message: text.answered(formatNumber(test.connectMs, localeTag, 0)),
      };
    case "refused":
      return { tone: "error", message: text.routeError(test.error) };
    case "failed":
      return { tone: "error", message: text.testFailed(test.error, test.code) };
  }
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
  routeTest,
  onDraft,
  onTest,
  onApply,
  onRetry,
  onDiscard,
}: {
  settings: MailboxSettings | null;
  draft: MailboxDraft | null;
  loading: boolean;
  loadError: string | null;
  applying: boolean;
  applyError: MailboxApplyError | null;
  applied: boolean;
  /** The pasted route's latest test, shown only beside the text it ran on. */
  routeTest: MailboxRouteTest;
  onDraft(draft: MailboxDraft): void;
  onTest(): void;
  onApply(): void;
  onRetry(): void;
  /** Returns the draft to the saved choice. */
  onDiscard(): void;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.mailbox;
  const retryFocus = useOwnedRetryFocus(() => document.getElementById("settings-mailbox-title")
    ?.closest<HTMLElement>("[data-scope='settings-page'][data-part='root']") ?? null, loading);
  const graceEnds =
    settings === null || settings.graceEndsAtMs === null
      ? null
      : formatDateTime(settings.graceEndsAtMs, localeTag);
  const shownTest = draft === null ? IDLE_ROUTE_TEST : routeTestFor(routeTest, draft.customText);
  const testing = shownTest.kind === "testing";
  const outcome = testOutcome(shownTest, text, localeTag);
  const dirty = settings !== null && draft !== null && mailboxDraftDirty(draft, settings);
  // A card moved away from the saved choice can be pointed back at it by applying it again.
  const canSave =
    dirty ||
    (settings !== null &&
      settings.fallbackReason !== null &&
      settings.fallbackReason !== "waits_for_network");

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onApply();
  }

  const options: HubRadioOption[] = settings === null ? [] : [
    {
      value: "operator",
      // Recommended only where it can be chosen.
      label: settings.operatorAvailable ? (
        <>
          {text.operator}
          <HubBadge kind="label" tone="positive" value={text.recommended} />
          <HubVisuallyHidden> ({text.recommended})</HubVisuallyHidden>
        </>
      ) : (
        text.operator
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
          <span data-selectable="">{text.refusal(loadError, null)}</span>
          <HubButton type="button" variant="secondary" size="sm" busy={loading}
            disabled={loading} busyLabel={messages.common.loading}
            onClick={(event) => { retryFocus(event.currentTarget); onRetry(); }}>
            {messages.common.retry}
          </HubButton>
        </SettingsResult>
      )}
      {settings !== null && draft !== null && (
        <form
          data-scope="settings-mailbox" data-part="form"
          aria-busy={applying || undefined}
          onSubmit={submit}
          className="hub-has-scope hub-scope-settings-mailbox hub-has-part hub-part-form"
        >
          <dl data-scope="settings-page" data-part="diagnostics"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-diagnostics"
          >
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
            <p data-scope="settings-page" data-part="note" data-type="caption"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
            >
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
                <HubTextArea
                  value={draft.customText}
                  rowsMin={7}
                  rowsMax={14}
                  disabled={applying}
                  onChange={(event) => onDraft({ ...draft, customText: event.target.value })}
                />
              </HubField>
              <div data-scope="settings-mailbox" data-part="route-actions"
                className={
                  "hub-has-scope " +
                  "hub-scope-settings-mailbox " +
                  "hub-has-part " +
                  "hub-part-route-actions"
                }
              >
                <HubButton
                  type="button"
                  size="compact"
                  busy={testing}
                  disabled={applying}
                  onClick={onTest}
                >
                  {testing ? text.testing : text.test}
                </HubButton>
                {outcome !== null && (
                  <p
                    data-scope="settings-mailbox"
                    data-part="route-test"
                    data-tone={outcome.tone}
                    role="status"
                    className={
                      "hub-has-scope " +
                      "hub-scope-settings-mailbox " +
                      "hub-has-part " +
                      "hub-part-route-test"
                    }
                  >
                    {outcome.message}
                  </p>
                )}
              </div>
            </SettingsGroup>
          )}
          {applying && draft.choice === "custom" && (
            <p role="status" data-scope="settings-page" data-part="loading"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
            >
              <HubSpinner size={16} />
              {text.checking}
            </p>
          )}
          <SettingsSaveBar
            dirty={dirty}
            canSave={canSave}
            busy={applying}
            label={text.apply}
            icon={<Check aria-hidden="true" size={16} />}
            onDiscard={onDiscard}
            feedback={applyError?.kind === "refused" ? {
              id: `refused:${applyError.code}`,
              tone: "error",
              message: text.refusal(applyError.code, graceEnds),
            } : applied && settings.fallbackReason !== "waits_for_network" ? {
              id: "applied",
              tone: "success",
              message: text.applied,
            } : null}
          />
        </form>
      )}
    </SettingsPage>
  );
}
