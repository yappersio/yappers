import { useEffect, useRef, useState } from "react";
import { commandErrorCode } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { checkMailboxChange, confirmMailboxChange, getMailboxSettings,
  type MailboxCheck, type MailboxChoice, type MailboxSettingInput, type MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import { readServerLink } from "../../bridge/serverLinkBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { openExternalUrl } from "../../bridge/linkOpenerBridge";
import { SERVER_GUIDE_URL } from "../../shared/links/externalLinks";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { MailboxSignupNotice } from "../mailbox/MailboxSignupNotice";
import { SettingsGroup, SettingsLoading, SettingsPage, SettingsResult, SettingsRow } from "./SettingsPage";
import { parseMailboxRouteText } from "./mailboxSettingsModel";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import { clockTimeFormat, formatNumber } from "../../i18n/format";
import type { CommunityMailbox } from "../../bridge/communityCatalogBridge";
import { CommunityMailboxesGroup } from "./CommunityLists";
import { useCommunityCatalog, type CommunityCatalogState } from "./communityCatalog";

/** Mailbox administration is offered only inside this deliberately opened Settings section. */
export function SettingsMailboxSection() {
  const [settings, setSettings] = useState<MailboxSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(false);
  const busy = useRef(false);
  const pending = useRef(false);
  const community = useCommunityCatalog();
  async function load() {
    if (busy.current) { pending.current = true; return; }
    busy.current = true;
    try {
      const value = await getMailboxSettings();
      if (mounted.current) { setSettings(value); setError(null); }
    } catch (error) {
      if (mounted.current) setError(commandErrorCode(error));
    } finally {
      busy.current = false;
      if (mounted.current) setLoading(false);
      if (pending.current) {
        pending.current = false;
        if (mounted.current) void load();
      }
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
    onRetry={() => void load()} onChanged={setSettings} community={community} />;
}

/** Store ids (lowercase hex) the account's mailbox uses now: configured, or chosen and pending. */
export function mailboxStoresInUse(settings: MailboxSettings): string[] {
  const hex = (bytes: readonly number[]) => bytes.map((byte) => byte.toString(16).padStart(2, "0")).join("");
  const stores = new Set(settings.configuredStores);
  for (const source of settings.customSources ?? []) stores.add(hex(source.storeId));
  return [...stores];
}

export function MailboxSettingsView({ settings, loading, loadError, onRetry, onChanged, community = null }: {
  settings: MailboxSettings | null; loading: boolean; loadError: string | null;
  onRetry(): void; onChanged?(settings: MailboxSettings): void;
  /** The community mailbox list; `null` leaves it out. */
  community?: CommunityCatalogState | null;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.mailbox;
  const [preset, setPreset] = useState<{ mailbox: CommunityMailbox; nonce: number } | null>(null);
  return <SettingsPage titleId="mailbox-title" title={text.title}
    description={<>
      {text.description}{" "}
      <HubButton type="button" variant="link" size="sm"
        onClick={() => void openExternalUrl(SERVER_GUIDE_URL).catch(() => undefined)}
      >
        {messages.network.serverGuide}
      </HubButton>
    </>}
    info={<HubTermTip term="mailbox" />}>
    {loading && <SettingsLoading label={messages.common.loading} />}
    {loadError !== null && <SettingsResult tone="error">{text.loadError}
      <HubButton type="button" variant="secondary" onClick={onRetry}>{messages.common.retry}</HubButton>
    </SettingsResult>}
    {settings !== null && <>
      <SettingsGroup>
        <SettingsRow label={text.setupStatus}>
          <span data-type="body">{settings.status === "configured" ? text.setUp : text.notSetUp}</span>
        </SettingsRow>
        <SettingsRow label={text.deliveryHealth}>
          <span data-type="body">{text.health[settings.deliveryHealth]}</span>
        </SettingsRow>
        {settings.status === "setup_pending" && settings.signup === null && <SettingsResult tone="warning">{text.setupPending}</SettingsResult>}
        {settings.pendingDevices > 0 && <SettingsResult tone="warning">{formatNumber(settings.pendingDevices, localeTag, 0)} {text.switch.devicesPending}</SettingsResult>}
        <MailboxSignupNotice status={settings.signup} />
      </SettingsGroup>
      {community !== null && <CommunityMailboxesGroup state={community} inUse={mailboxStoresInUse(settings)}
        canChange={settings.canChange} disabled={false}
        onUse={mailbox => setPreset(held => ({ mailbox, nonce: (held?.nonce ?? 0) + 1 }))} />}
      <MailboxAdvanced settings={settings} onChanged={onChanged} preset={preset} />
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

function MailboxAdvanced({ settings, onChanged, preset = null }: {
  settings: MailboxSettings; onChanged?: (settings: MailboxSettings) => void;
  /** A community mailbox the person chose: the change flow opens with it filled in and checks it. */
  preset?: { mailbox: CommunityMailbox; nonce: number } | null;
}) {
  const { locale, localeTag, messages } = useI18n();
  const text = messages.mailbox.switch;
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
  const checksRef = useRef<HTMLDivElement>(null);
  async function check(nextChoice: MailboxChoice = choice, nextRoute: string = route) {
    if (busy || !settings.canChange) return;
    reset(); setChecking(true);
    try {
      const input = await mailboxChangeInput(nextChoice, nextRoute);
      const result = await checkMailboxChange(input);
      if (live.current) { checked.current = { choice: nextChoice, route: nextRoute, input }; setChecks(result); }
    } catch { if (live.current) setError(text.invalid); }
    finally { if (live.current) setChecking(false); }
  }
  // A community mailbox chosen above: the same check and confirmation as a pasted service.
  useEffect(() => {
    if (preset === null || !settings.canChange) return;
    const nextRoute = JSON.stringify([preset.mailbox.source], null, 2);
    setOpen(true); setChoice("custom"); setRoute(nextRoute);
    void check("custom", nextRoute).then(() => checksRef.current?.scrollIntoView?.({ block: "center" }));
    // Only a new choice (its nonce) starts this.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preset?.nonce]);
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
    {settings.accountId !== null && <SettingsGroup>
      <SettingsRow label={text.account}>
        <HubCopyField value={settings.accountId} label={text.account} copyLabel={text.copy}
          copiedLabel={text.copied} failedLabel={text.error} format="middle" />
      </SettingsRow>
    </SettingsGroup>}
    {!settings.canChange ? <p data-type="body">{text.main}</p> : <SettingsGroup title={text.change} description={text.probe}>
      <HubRadioGroup legend={text.choices} value={choice} disabled={busy} options={[
        { value: "operator", label: text.operator, disabled: !settings.operatorAvailable },
        { value: "custom", label: text.custom },
        { value: "mixed", label: text.mixed, description: text.recommend, disabled: !settings.operatorAvailable },
      ]} onValueChange={value => { reset(); setChoice(value as MailboxChoice); }} />
      {choice !== "operator" && <HubField label={text.route}><HubTextArea value={route} rowsMin={4} rowsMax={9} disabled={busy}
        onChange={event => { reset(); setRoute(event.target.value); }} /></HubField>}
      <div ref={checksRef} aria-live="polite" data-scope="settings-mailbox" data-part="checks"
        className="hub-has-scope hub-scope-settings-mailbox hub-has-part hub-part-checks">
        {checks.map(check => {
          const failed = text.labels.findIndex((_, index) => (check.passed & (1 << index)) === 0);
          return <div key={check.store} data-scope="settings-mailbox" data-part="check"
            className="hub-has-scope hub-scope-settings-mailbox hub-has-part hub-part-check">
            <code data-type="meta" style={{ overflowWrap: "anywhere" }}>{check.store}</code>
            <ol>{text.labels.map((label, index) => <li key={label} data-type="caption">
              {label}: {(check.passed & (1 << index)) !== 0 ? text.passed : index === failed ? text.failed : text.pending}
              {index === failed && <p data-type="caption">{check.reason !== null && check.reason !== "check_failed" ? text.reasons[check.reason] : text.failures[index]}</p>}
            </li>)}</ol>
            <p data-type="meta">{text.checked}: {clockTimeFormat(localeTag).format(check.checkedAt)}</p>
          </div>;
        })}
      </div>
      {error !== null && <SettingsResult tone="error">{error}</SettingsResult>}
      {requested && <SettingsResult tone="warning">{text.requested}</SettingsResult>}
      <div data-scope="settings-page" data-part="group-actions"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-group-actions">
        <HubButton type="button" variant="secondary" state={Boolean(checking) ? "busy" : "idle"} busyLabel={text.checking} disabled={busy}
          onClick={() => void check()}>{text.check}</HubButton>
        <HubButton type="button" variant="primary" state={Boolean(applying) ? "busy" : "idle"} disabled={busy || !mailboxChecksPassed(checks)}
          onClick={() => void review()}>{text.review}</HubButton>
      </div>
    </SettingsGroup>}
  </HubDisclosure>;
}
