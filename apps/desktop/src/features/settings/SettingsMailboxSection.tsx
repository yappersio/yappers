import { useEffect, useRef, useState } from "react";
import { commandErrorCode } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { checkMailboxChange, confirmMailboxChange, getMailboxSettings,
  type MailboxCheck, type MailboxChoice, type MailboxSettingInput, type MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import { readServerLink } from "../../bridge/serverLinkBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";
import { parseMailboxRouteText, type MailboxRouteTextError } from "./mailboxSettingsModel";
import { mailboxSwitchCopy } from "./mailboxSwitchCopy";

export type MailboxApplyError = { kind: "invalid"; error: MailboxRouteTextError } | { kind: "refused"; code: string };

/** Mailbox administration is offered only inside this deliberately opened Settings section. */
export function SettingsMailboxSection() {
  const [settings, setSettings] = useState<MailboxSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(false);
  const busy = useRef(false);
  async function load() {
    if (busy.current) return;
    busy.current = true;
    try {
      const value = await getMailboxSettings();
      if (mounted.current) { setSettings(value); setError(null); }
    } catch (error) {
      if (mounted.current) setError(commandErrorCode(error));
    } finally {
      busy.current = false;
      if (mounted.current) setLoading(false);
    }
  }
  useEffect(() => {
    mounted.current = true;
    let stop: (() => void) | undefined;
    void load();
    void listenForInvalidations(() => { void load(); }).then(unlisten => {
      if (mounted.current) stop = unlisten; else unlisten();
    }).catch(() => {});
    return () => { mounted.current = false; stop?.(); };
  }, []);
  return <MailboxSettingsView settings={settings} loading={loading} loadError={error}
    onRetry={() => void load()} onChanged={setSettings} />;
}

export function MailboxSettingsView({ settings, loading, loadError, onRetry, onChanged }: {
  settings: MailboxSettings | null; loading: boolean; loadError: string | null;
  onRetry(): void; onChanged?(settings: MailboxSettings): void;
}) {
  const { messages, locale } = useI18n();
  const text = messages.mailbox;
  return <SettingsPage titleId="mailbox-title" scope="settings-mailbox" title={text.title} description={text.description}>
    {loading && <p role="status">{messages.common.loading}</p>}
    {loadError !== null && <SettingsResult tone="error">{text.loadError}
      <HubButton type="button" variant="secondary" onClick={onRetry}>{messages.common.retry}</HubButton>
    </SettingsResult>}
    {settings !== null && <>
      <SettingsGroup>
        <dl><dt>{text.setupStatus}</dt><dd>{settings.status === "configured" ? text.setUp : text.notSetUp}</dd>
          <dt>{text.deliveryHealth}</dt><dd>{text.health[settings.deliveryHealth]}</dd></dl>
        {settings.status === "setup_pending" && <SettingsResult tone="warning">{text.setupPending}</SettingsResult>}
        {settings.pendingDevices > 0 && <SettingsResult tone="warning">{settings.pendingDevices} {mailboxSwitchCopy[locale].devicesPending}</SettingsResult>}
      </SettingsGroup>
      <MailboxAdvanced settings={settings} onChanged={onChanged} />
    </>}
  </SettingsPage>;
}

/** Only one explicitly chosen home service; no first-two truncation of pasted catalogs. */
export async function mailboxChangeInput(choice: MailboxChoice, text: string): Promise<MailboxSettingInput> {
  if (choice === "operator") return { choice };
  if (text.trim().startsWith("yappers-server:")) return { choice, sources: [(await readServerLink(text.trim())).mailbox] };
  const parsed = parseMailboxRouteText(text);
  if (!parsed.ok || parsed.sources.length !== 1) throw new Error("mailbox_configuration_invalid");
  return { choice, sources: parsed.sources };
}

export function mailboxChecksPassed(checks: readonly MailboxCheck[]): boolean {
  return checks.length > 0 && checks.every(check => check.passed === 63 && check.reason === null);
}

function MailboxAdvanced({ settings, onChanged }: { settings: MailboxSettings; onChanged?: (settings: MailboxSettings) => void }) {
  const { locale } = useI18n();
  const text = mailboxSwitchCopy[locale];
  const confirm = useConfirm();
  const [open, setOpen] = useState(false);
  const [choice, setChoice] = useState<MailboxChoice>(settings.choice);
  const [route, setRoute] = useState(settings.customSources === null ? "" : JSON.stringify(settings.customSources, null, 2));
  const [checks, setChecks] = useState<MailboxCheck[]>([]);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [requested, setRequested] = useState(false);
  const checked = useRef<{ choice: MailboxChoice; route: string; input: MailboxSettingInput } | null>(null);
  const live = useRef(true);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  const busy = checking || applying;
  function reset() { checked.current = null; setChecks([]); setError(null); setRequested(false); }
  async function check() {
    if (busy || !settings.canChange) return;
    reset(); setChecking(true);
    try {
      const input = await mailboxChangeInput(choice, route);
      const result = await checkMailboxChange(input);
      if (live.current) { checked.current = { choice, route, input }; setChecks(result); }
    } catch { if (live.current) setError(text.invalid); }
    finally { if (live.current) setChecking(false); }
  }
  async function review() {
    const captured = checked.current;
    if (busy || captured === null || captured.choice !== choice || captured.route !== route || !mailboxChecksPassed(checks)) return;
    setApplying(true);
    try {
      const result = await confirm<MailboxSettings>({
        title: text.confirm, description: text.summary, confirmLabel: text.confirm, tone: "danger",
        typeToConfirm: { expected: text.phrase, prompt: text.prompt },
        target: { key: "mailbox-change", isCurrent: () => live.current && checked.current === captured },
        action: async () => {
          try { return { ok: true, value: await confirmMailboxChange(captured.input, text.phrase, locale) }; }
          catch { return { ok: false, message: text.error }; }
        },
      });
      if (live.current && result.status === "confirmed" && result.value !== undefined) {
        onChanged?.(result.value); reset(); setRequested(true);
      }
    } finally { if (live.current) setApplying(false); }
  }
  return <HubDisclosure open={open} onOpenChange={setOpen} trigger={text.advanced} heavy>
    {settings.accountId !== null && <SettingsGroup title={text.account}>
      <code style={{ overflowWrap: "anywhere" }}>{settings.accountId}</code>
      <HubButton type="button" variant="secondary" onClick={() => { void navigator.clipboard.writeText(settings.accountId!).catch(() => setError(text.error)); }}>{text.copy}</HubButton>
    </SettingsGroup>}
    {!settings.canChange ? <p>{text.main}</p> : <SettingsGroup title={text.change}>
      <HubRadioGroup legend={text.choices} value={choice} disabled={busy} options={[
        { value: "operator", label: text.operator, disabled: !settings.operatorAvailable },
        { value: "custom", label: text.custom },
        { value: "mixed", label: text.mixed, description: text.recommend, disabled: !settings.operatorAvailable },
      ]} onValueChange={value => { reset(); setChoice(value as MailboxChoice); }} />
      {choice !== "operator" && <HubField label={text.route}><HubTextArea value={route} rowsMin={4} rowsMax={9} disabled={busy}
        onChange={event => { reset(); setRoute(event.target.value); }} /></HubField>}
      <p>{text.probe}</p>
      <HubButton type="button" variant="secondary" busy={checking} disabled={busy} onClick={() => void check()}>{checking ? text.checking : text.check}</HubButton>
      <div aria-live="polite">
        {checking && <p role="status">{text.checking}</p>}
        {checks.map(check => {
          const failed = text.labels.findIndex((_, index) => (check.passed & (1 << index)) === 0);
          return <div key={check.store}>
            <code style={{ overflowWrap: "anywhere" }}>{check.store}</code>
            <ol>{text.labels.map((label, index) => <li key={label}>
              {label}: {(check.passed & (1 << index)) !== 0 ? text.passed : index === failed ? text.failed : text.pending}
              {index === failed && <p>{check.reason !== null && check.reason !== "check_failed" ? text.reasons[check.reason] : text.failures[index]}</p>}
            </li>)}</ol>
            <p>{text.checked}: {new Date(check.checkedAt).toLocaleTimeString(locale)}</p>
          </div>;
        })}
      </div>
      <HubButton type="button" busy={applying} disabled={busy || !mailboxChecksPassed(checks)} onClick={() => void review()}>{text.review}</HubButton>
      {error !== null && <SettingsResult tone="error">{error}</SettingsResult>}
      {requested && <SettingsResult tone="warning">{text.requested}</SettingsResult>}
    </SettingsGroup>}
  </HubDisclosure>;
}
