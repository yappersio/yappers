import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { Check, Plus, Trash2 } from "lucide-react";
import { useEffect, useReducer, useRef, useState, type FormEvent, type ReactNode } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  getMailboxSettings,
  setMailboxSettings,
  testMailbox,
  type MailboxCatalogSource,
  type MailboxSettings,
} from "../../bridge/mailboxSettingsBridge";
import {
  getRelaySettings,
  listenForRelayStatus,
  MAX_CUSTOM_RELAYS,
  testRelay,
  type RelayChoice,
  type RelaySettings,
  type RelayStatus,
} from "../../bridge/relaySettingsBridge";
import { applyDefaultServer, type ServerLinkApplied } from "../../bridge/serverLinkBridge";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { loadConnectionPrivacy, useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import type { MessageCatalog } from "../../i18n/types";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup, type HubRadioOption } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { applyBehindRestartWarning, singleFlight, useNetworkRestartGuard } from "./networkRestart";
import { CommunityRelaysGroup } from "./CommunityLists";
import { useCommunityCatalog, type CommunityCatalogState } from "./communityCatalog";
import {
  applyRelayDraft,
  checkRelayUrl,
  draftHasRoomForRelay,
  draftRelayUrls,
  latestRelayStatus,
  relayDraftChanges,
  relayDraftDirty,
  relayDraftDropsCustom,
  relayDraftReducer,
  relayHost,
  relayStatusLine,
  relayStatusTone,
  type RelayApplyError,
  type RelayDraft,
  type RelayField,
  type RelayFieldTest,
  type RelayStatusLine,
  withRelayScheme,
} from "./relaySettingsModel";
import { SettingsGroup, SettingsLoading, SettingsPage, SettingsResult, SettingsRow, SettingsSaveBar, SettingsTabs } from "./SettingsPage";
import { SettingsServerLinkGroup } from "./SettingsServerLinkGroup";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";

/** The draft before the settings arrive; replaced by them, its field ids never reused. */
const INITIAL_DRAFT: RelayDraft = {
  choice: "default",
  fields: [{ id: 0, text: "", revision: 0, test: { kind: "idle" } }],
  nextId: 1,
};

/** How often the custom mailbox's status row probes it again while the section is open. */
const MAILBOX_PROBE_EVERY_MS = 60_000;

/** What the custom mailbox's status row knows: probing, answering, or silent. */
export type MailboxProbe = "checking" | "answering" | "down";

/** The custom mailbox's route while the account uses it, else `null`. */
function customMailboxRoute(mailbox: MailboxSettings | null): MailboxCatalogSource | null {
  return mailbox !== null && mailbox.choice === "custom" ? mailbox.customSources?.[0] ?? null : null;
}

/** Stable configured service identity; endpoint hints are not mailbox identity. */
function mailboxRouteHost(source: MailboxCatalogSource): string {
  return source.storeId.map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** One write's outcome, its refusal's code kept for the toast. */
type WriteOutcome<T> = { ok: true; value: T } | { ok: false; code: string };

async function written<T>(write: () => Promise<T>): Promise<WriteOutcome<T>> {
  try {
    return { ok: true, value: await write() };
  } catch (error) {
    return { ok: false, code: commandErrorCode(error) };
  }
}

/**
 * The settings page's network section (plan slice N1): the default relays
 * or up to three of the user's own, each testable, applied on this device,
 * with what the relays do now as the `relay-status-changed` event reports
 * it. A changed choice restarts a running network, so the person is warned
 * first (test round 1, T39; see `networkRestart.ts`). Below it, "Add your
 * server" takes a self-hosted server's link, its relays and mailbox at once
 * (`SettingsServerLinkGroup.tsx`). While the account uses a custom mailbox
 * (a server's), a status row probes it now and then and, when it is silent, offers the Yappers
 * mailbox; dropping the custom relays offers to drop that mailbox with them, in one restart.
 */
export function SettingsNetworkSection() {
  const [settings, setSettings] = useState<RelaySettings | null>(null);
  const [mailbox, setMailbox] = useState<MailboxSettings | null>(null);
  const [mailboxProbe, setMailboxProbe] = useState<MailboxProbe | null>(null);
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
  const community = useCommunityCatalog();

  async function loadCurrent() {
    if (readBusy.current || !mounted.current) return;
    const generation = loadGeneration.current + 1;
    loadGeneration.current = generation;
    readBusy.current = true;
    setLoading(true);
    try {
      const [value, mailboxValue] = await Promise.all([
        getRelaySettings(),
        // The mailbox row is extra: the relays show without it.
        getMailboxSettings().catch(() => null),
      ]);
      if (!mounted.current || loadGeneration.current !== generation) return;
      setSettings(value);
      setMailbox(mailboxValue);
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

  const probedRoute = customMailboxRoute(mailbox);
  const probedRouteKey = probedRoute === null ? null : JSON.stringify(probedRoute);
  const statusKind = status?.kind ?? null;
  // Probed when the section opens, again when the relays change what they do (a fallback above
  // all), and every minute while it stays open.
  useEffect(() => {
    if (probedRoute === null) {
      setMailboxProbe(null);
      return;
    }
    let disposed = false;
    const route = probedRoute;
    async function probe() {
      setMailboxProbe((held) => held ?? "checking");
      let next: MailboxProbe | null;
      try {
        const result = await testMailbox(route);
        next = result.ok
          ? "answering"
          : result.error === "unreachable" || result.error === "not_a_mailbox"
            ? "down"
            : null;
      } catch {
        next = null;
      }
      if (!disposed) setMailboxProbe(next);
    }
    void probe();
    const timer = window.setInterval(() => void probe(), MAILBOX_PROBE_EVERY_MS);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
    // The route's content, not its object identity, decides a new probe.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [probedRouteKey, statusKind]);

  function changed() {
    setApplyError(null);
    setApplied(false);
  }

  /** The default relays and the Yappers mailbox took over (one restart). */
  function tookDefaultServer(applied: ServerLinkApplied) {
    loadGeneration.current += 1;
    setSettings(applied.relays);
    setMailbox(applied.mailbox);
    setStatus((held) => latestRelayStatus(held, applied.relays.status));
    dispatch({ type: "reset", settings: applied.relays });
    toast.show({ tone: "positive", title: messages.network.toastServerDefault, owner: "settings-save" });
  }

  async function switchToYappersMailbox() {
    if (settings === null) return;
    await once(async () => {
      const generation = actionGeneration.current + 1;
      actionGeneration.current = generation;
      const current = () => actionGeneration.current === generation;
      const guarded = await applyBehindRestartWarning(guard, settings.applies, current, () =>
        written(() => setMailboxSettings({ choice: "operator" })),
      );
      if (guarded.status !== "done" || !current()) return;
      const outcome = guarded.value;
      if (outcome.ok) {
        setMailbox(outcome.value);
        toast.show({ tone: "positive", title: messages.network.toastMailboxDefault, owner: "settings-save" });
      } else {
        toast.show({ tone: "danger", title: messages.mailbox.refusal(outcome.code, null), owner: "settings-save" });
      }
    });
  }

  async function test(field: RelayField) {
    const { id, revision } = field;
    const checked = checkRelayUrl(withRelayScheme(field.text));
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
      let withMailbox = false;
      if (relayDraftDropsCustom(draft, settings)) {
        const serverMailbox = customMailboxRoute(mailbox) !== null;
        // The switch inside the question writes here; on by default.
        const choice = { mailbox: serverMailbox };
        const answer = await confirm({
          title: messages.network.dropCustomTitle,
          description: serverMailbox
            ? messages.network.dropCustomMailboxDescription
            : messages.network.dropCustomDescription,
          details: serverMailbox ? (
            <AlsoMailboxSwitch
              label={messages.network.dropCustomMailboxSwitch}
              onChange={(on) => {
                choice.mailbox = on;
              }}
            />
          ) : undefined,
          confirmLabel: messages.network.dropCustomConfirm,
          tone: "danger",
        });
        if (answer.status !== "confirmed" || !current()) return;
        withMailbox = serverMailbox && choice.mailbox;
      }
      if (withMailbox) {
        const both = await applyBehindRestartWarning(guard, settings.applies, current, async () => {
          setApplying(true);
          changed();
          try {
            return await written(applyDefaultServer);
          } finally {
            if (current()) setApplying(false);
          }
        });
        if (both.status !== "done" || !current()) return;
        if (both.value.ok) tookDefaultServer(both.value.value);
        else setApplyError({ kind: "refused", code: both.value.code });
        return;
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
          onApplied={({ relays, mailbox: linked }) => {
            // As a save's answer: newer than any read under way.
            loadGeneration.current += 1;
            setSettings(relays);
            setMailbox(linked);
            setStatus((held) => latestRelayStatus(held, relays.status));
            dispatch({ type: "reset", settings: relays });
            changed();
          }}
        />
      )}
      settings={settings}
      status={status}
      mailboxRoute={customMailboxRoute(mailbox)}
      mailboxProbe={mailboxProbe}
      onUseYappersMailbox={() => void switchToYappersMailbox()}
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
      community={community}
      onUseListed={(url, on) => {
        dispatch({ type: "use_listed", url, on });
        changed();
      }}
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
    case "space":
      return text.statusSpace(line.host);
    case "space_connecting":
      return text.statusSpaceConnecting;
    case "fallen_back":
      return text.statusFallenBack;
    case "last_resort":
      return text.statusLastResort;
  }
}

/** The section as it renders one state; see {@link SettingsNetworkSection}. */
export function NetworkSettingsView({
  settings,
  status,
  mailboxRoute = null,
  mailboxProbe = null,
  onUseYappersMailbox = () => {},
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
  community = null,
  onUseListed = () => {},
}: {
  settings: RelaySettings | null;
  /** The newest relay status, by its `seq`, from the settings, a save's answer or the event. */
  status: RelayStatus | null;
  /** The custom mailbox the account uses, whose status row shows; `null` for none. */
  mailboxRoute?: MailboxCatalogSource | null;
  /** Its last probe, `null` before one or when the probe could not run. */
  mailboxProbe?: MailboxProbe | null;
  onUseYappersMailbox?(): void;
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
  /** The community relay list; `null` leaves it out. */
  community?: CommunityCatalogState | null;
  /** A listed relay ticked or unticked: the draft's fields follow. */
  onUseListed?(url: string, on: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.network;
  // R7-4: privacy mode uses a Space's relay only once the user trusts it.
  const privacy = useConnectionPrivacy().settings?.connectionPrivacy;
  useEffect(() => { void loadConnectionPrivacy(); }, []);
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
      description: privacy === "private" ? text.defaultRelaysHintPrivate : text.defaultRelaysHint,
    },
    { value: "custom", label: text.ownRelays, description: text.ownRelaysHint },
  ];

  return (
    <SettingsPage
      titleId="settings-network-title"
      title={text.title}
      description={text.description}
      info={<HubTermTip term="relay" />}
    >
      <SettingsTabs label={text.title} tabs={[
      { id: "relays", label: text.title, content: <>
      {loading && settings === null && loadError === null && (
        <SettingsLoading label={messages.common.loading} />
      )}
      {loadError !== null && settings === null && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          <span data-selectable="">{text.loadError}</span>
          <HubButton type="button" variant="secondary" size="sm" state={Boolean(loading) ? "busy" : "idle"}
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
              testing={applying && draft.choice === "custom"}
              text={text}
            />
          )}
          {mailboxRoute !== null && (
            <MailboxStatusGroup
              host={mailboxRouteHost(mailboxRoute)}
              probe={mailboxProbe}
              disabled={applying}
              onUseYappersMailbox={onUseYappersMailbox}
              text={text}
            />
          )}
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
                        : applyError?.kind === "unreachable" && applyError.entry === index
                          ? text.relayUnreachable(relayHost(withRelayScheme(field.text)))
                          : null
                    }
                    onEdit={onEdit}
                    onRemove={onRemove}
                    onTest={onTest}
                  />
                ))}
                {draft.fields.length < MAX_CUSTOM_RELAYS && (
                  <HubButton type="button" variant="ghost" size="sm" disabled={applying} onClick={onAdd}>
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
              {settings.pkarr !== null && (
                <SettingsRow label={text.pkarrLabel}>
                  <span data-scope="settings-network" data-part="pkarr" data-selectable=""
                    className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-pkarr"
                  >
                    {relayHost(settings.pkarr)}
                  </span>
                </SettingsRow>
              )}
            </SettingsGroup>
          )}
          {community !== null && (
            <CommunityRelaysGroup
              state={community}
              selected={draftRelayUrls(draft)}
              roomLeft={draftHasRoomForRelay(draft)}
              disabled={applying}
              onToggle={onUseListed}
            />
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
      </> },
      ...(settings !== null ? [{ id: "server", label: messages.settings.tabServer, content: serverLink }] : []),
      ]} />
    </SettingsPage>
  );
}

/** What the relays do now, its dot toned by it; while a choice applies, that it is applying. */
function RelayStatusRow({
  line,
  applying,
  testing,
  text,
}: {
  line: RelayStatusLine;
  applying: boolean;
  /** A custom choice is applying: the backend probes its relays first. */
  testing: boolean;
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
      {testing ? text.statusTesting : applying ? text.statusApplying : statusText(line, text)}
    </p>
  );
}

/**
 * The custom mailbox the account uses and whether it answers; when it does not, a second row
 * offers the Yappers mailbox. Labels left, value and button right.
 */
function MailboxStatusGroup({
  host,
  probe,
  disabled,
  onUseYappersMailbox,
  text,
}: {
  host: string;
  probe: MailboxProbe | null;
  disabled: boolean;
  onUseYappersMailbox(): void;
  text: MessageCatalog["network"];
}) {
  const value =
    probe === "answering"
      ? text.mailboxAnswering
      : probe === "down"
        ? text.mailboxNotAnswering
        : probe === "checking"
          ? text.mailboxChecking
          : null;
  const tone = probe === "answering" ? "positive" : probe === "down" ? "warning" : "busy";
  return (
    <SettingsGroup>
      <SettingsRow label={text.mailboxLabel} description={host}>
        {value !== null && (
          <span data-scope="settings-network" data-part="mailbox-status" data-tone={tone}
            aria-live="polite"
            className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-mailbox-status"
          >
            <span data-scope="settings-network" data-part="status-dot" aria-hidden="true"
              className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-status-dot"
            />
            {value}
          </span>
        )}
      </SettingsRow>
      {probe === "down" && (
        <SettingsRow label={text.mailboxDefaultLabel} description={text.mailboxDownNote}>
          <HubButton type="button" size="sm" disabled={disabled} onClick={onUseYappersMailbox}>
            {text.mailboxUseDefault}
          </HubButton>
        </SettingsRow>
      )}
    </SettingsGroup>
  );
}

/** The switch in the drop-relays question: also leave the server's mailbox; on at first. */
function AlsoMailboxSwitch({ label, onChange }: { label: string; onChange(on: boolean): void }) {
  const [on, setOn] = useState(true);
  return (
    <HubSwitch
      checked={on}
      label={label}
      onCheckedChange={(next) => {
        setOn(next);
        onChange(next);
      }}
    />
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
        <HubTextField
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
        <HubButton type="button" size="sm" state={Boolean(testing) ? "busy" : "idle"} disabled={disabled} onClick={() => onTest(field)}>
          {testing ? text.testing : text.test}
        </HubButton>
        {removable && (
          <HubIconButton
            type="button"
            size="sm"
            label={text.removeRelay(position)}
            disabled={disabled}
            onClick={() => onRemove(field.id)}
           icon={<Trash2 aria-hidden="true" size={16} />} />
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
