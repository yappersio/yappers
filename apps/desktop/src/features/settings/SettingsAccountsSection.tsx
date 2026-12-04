// Settings › Accounts (#156): the same accounts the identity strip lists,
// each with its name on this device (saved on blur or Enter), the last use,
// its state, what it does while not in use (multi-account Seeder; desktop
// only), and Remove only on the open account. Removing the open account
// turns its push off first; a refusal asks once more and then forces.

import { useEffect, useRef, useState } from "react";

import type { AccountSlotEntry, WhileInactiveMode } from "../../bridge/accountsBridge";
import { accountsSetWhileInactive, WHILE_INACTIVE_MODES } from "../../bridge/accountsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { ACCOUNT_ROW_AVATAR_SIZE, AccountAvatar } from "../../shared/ui/account/AccountAvatar";
import {
  accountLabel,
  removeAccount,
  renameAccount,
} from "../../features/accounts/accountActions";
import { ACCOUNT_LABEL_MAX_CHARS } from "../../bridge/accountsBridge";
import { applyAccounts, loadAccounts, useAccounts } from "../../features/accounts/accountsStore";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";

function lastUsed(ms: number, localeTag: string): string {
  return new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}

/**
 * The slots Settings lists (pure). A slot that never held an account and that nobody named is an
 * abandoned empty one (an "Add account" left before onboarding, or the first-run slot another
 * slot took the place of): it is no account, so it is no row, as the account menu already treats
 * it. A setup slot the reader named, or the one in use, still shows with its Remove.
 */
export function listedAccountSlots(entries: readonly AccountSlotEntry[]): AccountSlotEntry[] {
  return entries.filter((entry) => entry.state !== "setup" || entry.active || entry.label.trim() !== "");
}

/** A mode string from the control, refused unless it is one of the three (pure). */
export function whileInactiveMode(value: string): WhileInactiveMode | null {
  return (WHILE_INACTIVE_MODES as readonly string[]).includes(value)
    ? (value as WhileInactiveMode)
    : null;
}

/**
 * What the account does while it is not the one in use: Off, Notices or Notices and sharing. A
 * select, not segments: "Notices and sharing" does not fit a third of a settings row, in Turkish
 * least of all (cut at 1440 px too). An account the app password seals stays at Off, the control
 * disabled with the reason.
 */
function WhileInactiveField({ entry }: { entry: AccountSlotEntry }) {
  const { locale, messages } = useI18n();
  const text = messages.accounts.whileInactive;
  const [busy, setBusy] = useState(false);
  const mode: WhileInactiveMode = entry.inactiveEligible ? entry.whileInactive : "off";
  const hint = !entry.inactiveEligible
    ? entry.passwordSealed ? text.lockedHint : text.unavailableHint
    : mode === "off" ? text.offHint
    : mode === "light" ? text.lightHint
    : `${text.seederHint} ${text.linkHint}`;

  async function choose(value: string): Promise<void> {
    const next = whileInactiveMode(value);
    if (busy || next === null || next === mode) return;
    setBusy(true);
    try {
      applyAccounts(await accountsSetWhileInactive(entry.slot, next));
    } catch (error) {
      toast.show({
        tone: "warning",
        title: commandErrorMessage(locale, error),
        dedupeKey: `settings:accounts:while-inactive:${entry.slot}`,
        owner: "settings-save",
      });
    } finally {
      setBusy(false);
    }
  }

  return (
    <HubField layout="row" label={text.label} description={hint}>
      <HubSelect
        label={text.label}
        labelVisibility="hidden"
        placeholder={text.label}
        width="match"
        value={mode}
        disabled={busy || !entry.inactiveEligible}
        options={[
          { value: "off", label: text.off },
          { value: "light", label: text.light },
          { value: "seeder", label: text.seeder },
        ]}
        onValueChange={(value) => void choose(value)}
      />
    </HubField>
  );
}

function AccountRow({ entry, whileInactive }: { entry: AccountSlotEntry; whileInactive: boolean }) {
  const { locale, localeTag, messages } = useI18n();
  const text = messages.accounts;
  const confirm = useConfirm();
  const name = accountLabel(entry, text);
  const [draft, setDraft] = useState(entry.label);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);

  useEffect(() => {
    setDraft(entry.label);
  }, [entry.label, entry.slot]);

  async function save(): Promise<void> {
    if (savingRef.current) return;
    const label = draft.trim();
    if (label === entry.label) return;
    savingRef.current = true;
    setSaving(true);
    const saved = await renameAccount(entry, label, text, locale);
    savingRef.current = false;
    setSaving(false);
    if (!saved) setDraft(entry.label);
  }

  const state = entry.state === "attention" ? text.row.attention
    : entry.state === "setup" ? text.row.setup : null;
  return (
    <div
      data-scope="settings-accounts"
      data-part="row"
      data-active={entry.active ? "" : undefined}
      className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-row"
    >
      <div
        data-scope="settings-accounts"
        data-part="main"
        className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-main"
      >
        <div
          data-scope="settings-accounts"
          data-part="identity"
          className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-identity"
        >
          <AccountAvatar entry={entry} name={name} size={ACCOUNT_ROW_AVATAR_SIZE} />
          <div
            data-scope="settings-accounts"
            data-part="meta"
            className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-meta"
          >
            {entry.lastActiveAtMs !== null && (
              <span data-type="caption">{text.row.lastUsed(lastUsed(entry.lastActiveAtMs, localeTag))}</span>
            )}
            {state !== null && <span data-type="caption">{state}</span>}
          </div>
        </div>
        <HubField
          layout="row"
          label={text.rename.label}
          description={text.rename.tip}
          counter={saving ? undefined : `${[...draft].length}/${ACCOUNT_LABEL_MAX_CHARS}`}
        >
          <HubTextField
            value={draft}
            maxLength={ACCOUNT_LABEL_MAX_CHARS}
            placeholder={entry.label === "" ? entry.displayName ?? undefined : undefined}
            onChange={(event) => setDraft(event.target.value)}
            onBlur={() => void save()}
            onKeyDown={(event) => {
              if (event.key !== "Enter") return;
              event.preventDefault();
              void save();
              event.currentTarget.blur();
            }}
          />
        </HubField>
        {whileInactive && entry.state !== "setup" && <WhileInactiveField entry={entry} />}
      </div>
      {entry.active ? (
        <div
          data-scope="settings-accounts"
          data-part="remove"
          className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-remove"
        >
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => void removeAccount(entry, confirm, text, locale)}
          >
            {text.remove.ok}
          </HubButton>
        </div>
      ) : (
        <p
          data-scope="settings-accounts"
          data-part="inactive"
          data-type="caption"
          className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-inactive"
        >
          {text.remove.inactive}
        </p>
      )}
    </div>
  );
}

export function SettingsAccountsSection() {
  const { locale, messages } = useI18n();
  const text = messages.accounts;
  const accounts = useAccounts();
  // An account is only ever not in use beside another; phones keep push only.
  const listed = listedAccountSlots(accounts.entries ?? []);
  const whileInactive = listed.length > 1 && !isMobileRuntime();

  useEffect(() => {
    void loadAccounts();
  }, []);

  return (
    <SettingsPage titleId="settings-accounts-title" title={text.menu.manage}>
      <SettingsGroup
        title={text.section}
        info={(
          <HubInfoTip label={text.section}>
            <p>{text.tip.oneOnline}</p>
            <p>{text.tip.wait}</p>
          </HubInfoTip>
        )}
      >
        {accounts.error !== null && (
          <SettingsResult tone="error">
            <span>{commandErrorMessage(locale, accounts.error)}</span>{" "}
            <HubButton type="button" variant="secondary" size="sm" onClick={() => void loadAccounts()}>
              {messages.common.retry}
            </HubButton>
          </SettingsResult>
        )}
        {listed.map((entry) => (
          <AccountRow key={entry.slot} entry={entry} whileInactive={whileInactive} />
        ))}
      </SettingsGroup>
    </SettingsPage>
  );
}
