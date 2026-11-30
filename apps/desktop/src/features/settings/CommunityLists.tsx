// The community list on Settings > Relays and Settings > Mailbox: who runs each entry, where,
// how fast it answers right now, and one control to use it. The list only offers; ticking a
// relay fills the custom relay draft (saved with the section's own Save), and choosing a
// mailbox opens the existing mailbox change flow with that service filled in.

import { RefreshCw } from "lucide-react";

import type {
  CommunityCatalog,
  CommunityMailbox,
  CommunityRelay,
} from "../../bridge/communityCatalogBridge";
import { openExternalUrl } from "../../bridge/linkOpenerBridge";
import { testMailbox } from "../../bridge/mailboxSettingsBridge";
import { testRelay } from "../../bridge/relaySettingsBridge";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import type { ConnectionPrivacySettings } from "../../bridge/connectionPrivacyBridge";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { useListedChecks, type CommunityCatalogState, type ListedProbe } from "./communityCatalog";
import { SettingsGroup, SettingsResult, SettingsRow } from "./SettingsPage";

type Text = MessageCatalog["community"];

/** A relay's connect time from the existing relay test, or `null` when it did not answer. */
async function probeRelay(relay: CommunityRelay): Promise<number | null> {
  const result = await testRelay(relay.url);
  return result.ok ? result.connectMs : null;
}

/** A mailbox's Describe time from the existing mailbox test, or `null` when it did not answer. */
async function probeMailbox(mailbox: CommunityMailbox): Promise<number | null> {
  const result = await testMailbox(mailbox.source);
  return result.ok ? result.connectMs : null;
}

function dateText(ms: number, localeTag: string): string {
  try {
    return new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }).format(ms);
  } catch {
    return new Date(ms).toISOString().slice(0, 10);
  }
}

/** Whether the connection mode known now rules checks out; the click reads it live again. */
function useChecksOff(): boolean {
  return checksOffFor(useConnectionPrivacy().settings);
}

/** Checks are off in privacy mode and on the local-only network; unknown until the mode is read. */
export function checksOffFor(settings: ConnectionPrivacySettings | null): boolean {
  return settings !== null && (!settings.applies || settings.connectionPrivacy !== "standard");
}

/**
 * The list's state line, Check all and Refresh; in privacy mode the line says why nothing is
 * fetched, and a refused check says why it did not run.
 */
function ListStatus({ state, text, disabled, checksOff, checksBlocked, onCheckAll }: {
  state: CommunityCatalogState; text: Text; disabled: boolean; checksOff: boolean;
  checksBlocked: boolean;
  onCheckAll(): void;
}) {
  const { localeTag, messages } = useI18n();
  const catalog = state.catalog;
  const empty = catalog === null || (catalog.relays.length === 0 && catalog.mailboxes.length === 0);
  return (
    <>
      {catalog?.privacyBlocked === true && (
        <SettingsResult tone="warning">{text.privacyBlocked}</SettingsResult>
      )}
      {catalog !== null && catalog.error !== null && !catalog.privacyBlocked && (
        <SettingsResult tone="warning">{text.error(catalog.error)}</SettingsResult>
      )}
      {state.failed && <SettingsResult tone="error">{text.loadFailed}</SettingsResult>}
      {(checksBlocked || checksOff) && state.catalog?.privacyBlocked !== true && <SettingsResult tone="warning">{text.checksOff}</SettingsResult>}
      <div data-scope="settings-community" data-part="status"
        className="hub-has-scope hub-scope-settings-community hub-has-part hub-part-status"
      >
        <p data-type="caption" aria-live="polite">
          {state.loading
            ? messages.common.loading
            : catalog?.fetchedAtMs != null
              ? text.updated(dateText(catalog.fetchedAtMs, localeTag))
              : empty
                ? text.empty
                : null}
        </p>
        {!empty && (
          <HubButton type="button" variant="ghost" size="sm" disabled={disabled || checksOff} onClick={onCheckAll}>
            {text.checkAll}
          </HubButton>
        )}
        <HubButton type="button" variant="ghost" size="sm" disabled={disabled || state.loading}
          state={state.refreshing ? "busy" : "idle"} busyLabel={text.refreshing}
          onClick={state.refresh}
        >
          <RefreshCw aria-hidden="true" size={15} />
          {text.refresh}
        </HubButton>
      </div>
    </>
  );
}

function latencyText(probe: ListedProbe | undefined, text: Text, localeTag: string): string | null {
  if (probe === undefined) return null;
  switch (probe.kind) {
    case "checking":
      return text.latencyChecking;
    case "answered":
      return text.latency(formatNumber(probe.ms, localeTag, 0));
    case "down":
      return text.latencyDown;
  }
}

/** Region, country, latency, notes and the operator's contact, under the entry's name. */
function EntryDetails({
  region,
  country,
  notes,
  contact,
  latency,
  retired,
  extra,
  checkName,
  checksOff,
  onCheck,
  text,
}: {
  region: string;
  country: string | null;
  notes: string | null;
  contact: string;
  latency: string | null;
  retired: boolean;
  extra?: string;
  /** The entry's name for the Check button's accessible name. */
  checkName: string;
  checksOff: boolean;
  onCheck(): void;
  text: Text;
}) {
  const place = country === null ? region : `${region} (${country})`;
  return (
    <span data-scope="settings-community" data-part="details"
      className="hub-has-scope hub-scope-settings-community hub-has-part hub-part-details"
    >
      <span>{[place, extra, latency].filter((part) => part != null).join(" · ")}</span>
      {notes !== null && <span data-selectable="">{notes}</span>}
      {retired && <span data-tone="warning">{text.noLongerListedNote}</span>}
      <span data-scope="settings-community" data-part="actions"
        className="hub-has-scope hub-scope-settings-community hub-has-part hub-part-actions"
      >
        <HubButton type="button" variant="link" size="sm" disabled={checksOff} onClick={onCheck}>
          {text.check}
          <HubVisuallyHidden>{`: ${checkName}`}</HubVisuallyHidden>
        </HubButton>
        <HubButton type="button" variant="link" size="sm"
          onClick={() => void openExternalUrl(contact).catch(() => undefined)}
        >
          {text.contact}
        </HubButton>
      </span>
    </span>
  );
}

function EntryName({ name, retired, inUse, text }: { name: string; retired: boolean; inUse: boolean; text: Text }) {
  return (
    <>
      {text.operator(name)}{" "}
      {retired && <HubBadge kind="label" tone="warning" emphasis="soft" size="xs" value={text.noLongerListed} />}
      {inUse && !retired && <HubBadge kind="label" tone="positive" emphasis="soft" size="xs" value={text.inUse} />}
    </>
  );
}

/**
 * Settings > Relays: the listed relays, each with a box that adds it to (or takes it from) the
 * custom relay draft. `selected` are the draft's canonical relay URLs; `roomLeft` is false once
 * three relays are named, so an unticked box then explains instead of doing nothing.
 */
export function CommunityRelaysGroup({
  state,
  selected,
  roomLeft,
  disabled,
  onToggle,
  probe = probeRelay,
  allowed,
}: {
  state: CommunityCatalogState;
  selected: readonly string[];
  roomLeft: boolean;
  disabled: boolean;
  onToggle(url: string, on: boolean): void;
  probe?: (relay: CommunityRelay) => Promise<number | null>;
  /** Whether a check may run now; the live connection mode by default. */
  allowed?: () => Promise<boolean>;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.community;
  const catalog: CommunityCatalog | null = state.catalog;
  const listed = catalog?.relays ?? [];
  const retired = catalog?.retiredRelays ?? [];
  // A check connects to the relay itself: only on a click, and never in privacy mode.
  const checks = useListedChecks<CommunityRelay>((relay) => relay.url, probe, allowed);
  const checksOff = useChecksOff();
  const rows = [...listed.map((relay) => ({ relay, retired: false })), ...retired.map((relay) => ({ relay, retired: true }))];
  return (
    <SettingsGroup title={text.relaysTitle} description={text.relaysDescription}>
      <ListStatus state={state} text={text} disabled={disabled} checksOff={checksOff} checksBlocked={checks.blocked}
        onCheckAll={() => checks.checkAll([...listed, ...retired])} />
      {rows.map(({ relay, retired: isRetired }) => {
        const checked = selected.includes(relay.url);
        const full = !checked && !roomLeft;
        return (
          <SettingsRow key={relay.url} wide
            label={<EntryName name={relay.operatorName} retired={isRetired} inUse={false} text={text} />}
            description={
              <EntryDetails region={relay.region} country={relay.country} notes={relay.notes}
                contact={relay.operatorContact} retired={isRetired} extra={hostOf(relay.url)}
                latency={latencyText(checks.results.get(relay.url), text, localeTag)}
                checkName={`${relay.operatorName}, ${hostOf(relay.url)}`} checksOff={checksOff}
                onCheck={() => checks.check(relay)} text={text} />
            }
          >
            <HubCheckbox
              checked={checked}
              disabled={disabled || full}
              description={full ? text.relayLimit : undefined}
              label={<>{text.useRelay}<HubVisuallyHidden>{`: ${relay.operatorName}, ${hostOf(relay.url)}`}</HubVisuallyHidden></>}
              onCheckedChange={(on) => onToggle(relay.url, on)}
            />
          </SettingsRow>
        );
      })}
      {rows.length > 0 && <p data-type="caption">{text.saveHint}</p>}
    </SettingsGroup>
  );
}

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/**
 * Settings > Mailbox: the listed mailboxes. The one in use says so; another offers "Use this
 * mailbox", which hands its service to the existing change flow (check, then confirm), so the
 * change reaches friends and Spaces exactly as a pasted service would.
 */
export function CommunityMailboxesGroup({
  state,
  inUse,
  canChange,
  disabled,
  onUse,
  probe = probeMailbox,
  allowed,
}: {
  state: CommunityCatalogState;
  /** Store ids (lowercase hex) the account uses now. */
  inUse: readonly string[];
  canChange: boolean;
  disabled: boolean;
  onUse(mailbox: CommunityMailbox): void;
  probe?: (mailbox: CommunityMailbox) => Promise<number | null>;
  allowed?: () => Promise<boolean>;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.community;
  const listed = state.catalog?.mailboxes ?? [];
  const retired = state.catalog?.retiredMailboxes ?? [];
  // A check reaches the mailbox through its own relays: only on a click, and never in privacy mode.
  const checks = useListedChecks<CommunityMailbox>((mailbox) => mailbox.storeId, probe, allowed);
  const checksOff = useChecksOff();
  const rows = [...listed.map((mailbox) => ({ mailbox, retired: false })), ...retired.map((mailbox) => ({ mailbox, retired: true }))];
  return (
    <SettingsGroup title={text.mailboxesTitle} description={text.mailboxesDescription}>
      <ListStatus state={state} text={text} disabled={disabled} checksOff={checksOff} checksBlocked={checks.blocked}
        onCheckAll={() => checks.checkAll([...listed, ...retired])} />
      {rows.map(({ mailbox, retired: isRetired }) => {
        const used = inUse.includes(mailbox.storeId);
        return (
          <SettingsRow key={mailbox.storeId} wide
            label={<EntryName name={mailbox.operatorName} retired={isRetired} inUse={used} text={text} />}
            description={
              <EntryDetails region={mailbox.region} country={mailbox.country} notes={mailbox.notes}
                contact={mailbox.operatorContact} retired={isRetired} extra={text.access[mailbox.access]}
                latency={latencyText(checks.results.get(mailbox.storeId), text, localeTag)}
                checkName={`${mailbox.operatorName}, ${mailbox.region}`} checksOff={checksOff}
                onCheck={() => checks.check(mailbox)} text={text} />
            }
          >
            {!used && canChange && !isRetired && (
              <HubButton type="button" size="sm" disabled={disabled} onClick={() => onUse(mailbox)}>
                {text.useMailbox}
                <HubVisuallyHidden>{`: ${mailbox.operatorName}, ${mailbox.region}`}</HubVisuallyHidden>
              </HubButton>
            )}
          </SettingsRow>
        );
      })}
    </SettingsGroup>
  );
}
