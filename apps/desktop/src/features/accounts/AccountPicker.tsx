// The startup picker (#156, owner decision 2026-11-15): when no account opens
// by itself the app starts here, with every account listed, its unread badge,
// its "Start with this account" checkbox and Add account. It reuses the account
// row pieces of the switcher and renders in the pre-product frame, so every look
// and both languages show it.

import { useEffect } from "react";

import {
  accountsList,
  listenForAccountsPushWake,
  type AccountSlotEntry,
} from "../../bridge/accountsBridge";
import { OnboardingCard } from "../../features/onboarding/OnboardingCard";
import { useI18n } from "../../i18n/I18nProvider";
import { AccountAvatar } from "../../shared/ui/account/AccountAvatar";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { takePendingRoutedSlot } from "../../shared/platform/routedSlot";
import {
  accountLabel,
  addAccount,
  setAccountAutoOpen,
  switchToAccount,
} from "./accountActions";
import { loadAccounts, useAccounts } from "./accountsStore";

function lastUsed(ms: number, localeTag: string): string {
  return new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}

function countText(count: number): string {
  return count > 99 ? "99+" : String(count);
}

export function AccountPicker({
  accounts: given,
}: {
  /** The registry rows, when the caller already holds them (the markup tests); else read here. */
  accounts?: readonly AccountSlotEntry[] | null;
}) {
  const { locale, localeTag, messages } = useI18n();
  const text = messages.accounts;
  const picker = text.picker;
  const confirm = useConfirm();
  const stored = useAccounts();
  const entries = given ?? stored.entries;

  useEffect(() => {
    if (given !== undefined) return undefined;
    void loadAccounts();
    let stop: (() => void) | undefined;
    let alive = true;
    void listenForAccountsPushWake(() => {
      void loadAccounts();
    }).then((unlisten) => {
      if (alive) stop = unlisten;
      else unlisten();
    }).catch(() => undefined);
    return () => {
      alive = false;
      stop?.();
    };
  }, [given]);

  // A routed notice tapped while the picker is up opens exactly its slot, even at a cold
  // start where the tap arrived before this page mounted.
  useEffect(() => {
    if (given !== undefined) return undefined;
    let alive = true;
    const openTapped = async () => {
      const slot = await takePendingRoutedSlot();
      if (!alive || slot === null) return;
      const rows = await accountsList().catch(() => null);
      if (!alive || rows === null) return;
      const entry = rows.find((row) => row.slot === slot && !row.active);
      if (entry !== undefined) void switchToAccount(entry, confirm, text, locale);
    };
    void openTapped();
    const tapped = () => void openTapped();
    window.addEventListener("hub:notification-click", tapped);
    return () => {
      alive = false;
      window.removeEventListener("hub:notification-click", tapped);
    };
  }, [given, confirm, text, locale]);

  const retry = (
    <HubButton variant="secondary" size="sm" onClick={() => void loadAccounts()}>
      {messages.common.retry}
    </HubButton>
  );

  return (
    <OnboardingCard
      title={picker.title}
      lead={<p>{picker.lead}</p>}
      actions={
        <HubButton variant="primary" size="lg" onClick={() => void addAccount(locale)}>
          {picker.add}
        </HubButton>
      }
      feedback={
        stored.error !== null && given === undefined ? (
          <span data-scope="accounts" data-part="picker-error">
            {retry}
          </span>
        ) : null
      }
    >
      {entries === null ? (
        stored.loading ? <HubLoading size="panel" label={messages.common.loading} /> : null
      ) : entries.length === 0 ? (
        <p data-scope="accounts" data-part="picker-empty" data-type="caption">
          {picker.empty}
        </p>
      ) : (
        <ul
          data-scope="accounts"
          data-part="picker-list"
          className="hub-has-scope hub-scope-accounts hub-has-part hub-part-picker-list"
        >
          {entries.map((entry) => {
            const name = accountLabel(entry, text);
            const state =
              entry.state === "attention"
                ? text.row.attention
                : entry.state === "setup"
                  ? text.row.setup
                  : entry.lastActiveAtMs !== null
                    ? text.row.lastUsed(lastUsed(entry.lastActiveAtMs, localeTag))
                    : null;
            const unread = entry.unreadCount > 0 ? picker.unread(entry.unreadCount) : null;
            return (
              <li
                key={entry.slot}
                data-account-picker-row=""
                data-slot={entry.slot}
                data-state={entry.state}
                className="hub-has-scope hub-scope-accounts hub-has-part hub-part-picker-row"
              >
                <button
                  type="button"
                  data-account-picker-start=""
                  aria-label={picker.open(name)}
                  onClick={() => void switchToAccount(entry, confirm, text, locale)}
                  className="hub-scope-accounts hub-part-picker-start"
                >
                  <AccountAvatar entry={entry} name={name} />
                  <span className="hub-scope-accounts hub-part-picker-name" translate="no" dir="auto">
                    {name}
                  </span>
                  {unread !== null && (
                    <span className="hub-scope-accounts hub-part-picker-unread">
                      <HubBadge kind="attention" tone="danger" value={entry.unreadCount} format={countText} />
                      <span className="hub-visually-hidden">{unread}</span>
                    </span>
                  )}
                  {state !== null && (
                    <span data-type="caption" className="hub-scope-accounts hub-part-picker-state">
                      {state}
                    </span>
                  )}
                </button>
                <HubCheckbox
                  checked={entry.autoOpen}
                  onCheckedChange={(checked) =>
                    void setAccountAutoOpen(entry, checked, locale)
                  }
                  label={picker.autoOpen}
                  size={16}
                  className="hub-scope-accounts hub-part-picker-auto"
                />
              </li>
            );
          })}
        </ul>
      )}
    </OnboardingCard>
  );
}
