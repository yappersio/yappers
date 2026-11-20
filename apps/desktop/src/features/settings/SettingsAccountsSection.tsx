// Settings › Accounts (#156): the same accounts the identity strip lists,
// each with its name on this device (saved on blur or Enter), the last use,
// its state, and Remove only on the open account. Removing the open account
// turns its push off first; a refusal asks once more and then forces.

import { useEffect, useRef, useState } from "react";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import {
  accountsKeepInactiveConnected,
  accountsSetKeepInactiveConnected,
} from "../../bridge/accountsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { ACCOUNT_ROW_AVATAR_SIZE, AccountAvatar } from "../../shared/ui/account/AccountAvatar";
import {
  accountLabel,
  removeAccount,
  renameAccount,
} from "../../features/accounts/accountActions";
import { ACCOUNT_LABEL_MAX_CHARS } from "../../bridge/accountsBridge";
import { loadAccounts, useAccounts } from "../../features/accounts/accountsStore";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";

function lastUsed(ms: number, localeTag: string): string {
  return new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}

function AccountRow({ entry }: { entry: AccountSlotEntry }) {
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
  const [keepConnected, setKeepConnected] = useState(true);
  const [keepBusy, setKeepBusy] = useState(false);

  useEffect(() => {
    void loadAccounts();
    let current = true;
    void accountsKeepInactiveConnected()
      .then((enabled) => {
        if (current) setKeepConnected(enabled);
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, []);

  async function setKeep(enabled: boolean): Promise<void> {
    if (keepBusy) return;
    setKeepBusy(true);
    try {
      setKeepConnected(await accountsSetKeepInactiveConnected(enabled));
    } catch (error) {
      toast.show({
        tone: "warning",
        title: commandErrorMessage(locale, error),
        dedupeKey: "settings:accounts:light",
        owner: "settings-save",
      });
    } finally {
      setKeepBusy(false);
    }
  }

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
        {(accounts.entries ?? []).length > 1 && !isMobileRuntime() && (
          <div
            data-scope="settings-accounts"
            data-part="keep-connected"
            className="hub-has-scope hub-scope-settings-accounts hub-has-part hub-part-keep-connected"
          >
            <HubSwitch
              checked={keepConnected}
              busy={keepBusy}
              label={text.keepConnected.label}
              description={text.keepConnected.description}
              onCheckedChange={(enabled) => void setKeep(enabled)}
            />
          </div>
        )}
        {(accounts.entries ?? []).map((entry) => (
          <AccountRow key={entry.slot} entry={entry} />
        ))}
      </SettingsGroup>
    </SettingsPage>
  );
}
