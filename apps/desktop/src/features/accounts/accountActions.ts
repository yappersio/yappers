// What the switcher and Settings › Accounts do (#156): add, switch, rename
// and remove an account, with the live-call confirmation and the host's
// typed refusals. The page reloads after a switch, add or active removal;
// the switching store carries the status across that reload.

import {
  accountsAdd,
  accountsRemove,
  accountsRename,
  accountsSetAutoOpen,
  accountsSwitch,
  type AccountSlotEntry,
} from "../../bridge/accountsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import type { Locale } from "../../i18n/locale";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { writeLookSeed } from "../../state/appearance/appearanceStorage";
import { liveNow } from "../lock/lockCallRuntime";
import { applyAccounts } from "./accountsStore";
import {
  beginSwitching,
  endSwitching,
} from "./switchingStore";

type AccountText = MessageCatalog["accounts"];

/** The row's name: the local label, else the display name as typed, else a neutral fallback. */
export function accountLabel(entry: AccountSlotEntry, text: AccountText): string {
  if (entry.label !== "") return entry.label;
  if (entry.displayName !== null && entry.displayName !== "") return entry.displayName;
  return text.row.unnamed;
}

function failureToast(locale: Locale, code: string): void {
  if (code === "account_switching") {
    beginSwitching("", "");
    return;
  }
  toast.show({ tone: "danger", title: commandErrorMessage(locale, code), owner: "accounts" });
}

async function switchNow(
  entry: AccountSlotEntry,
  force: boolean,
  confirm: Confirm,
  text: AccountText,
  locale: Locale,
): Promise<void> {
  beginSwitching(entry.slot, accountLabel(entry, text));
  try {
    await accountsSwitch(entry.slot, force);
  } catch (error) {
    endSwitching();
    const code = commandErrorCode(error);
    if (!force && (code === "account_switch_busy" || code === "account_switch_setup_running")) {
      const copy = code === "account_switch_busy" ? text.confirm.call : text.confirm.setup;
      const answer = await confirm({
        title: copy.title,
        description: copy.body,
        confirmLabel: text.confirm.call.ok,
        cancelLabel: text.confirm.call.cancel,
        tone: "danger",
      });
      if (answer.status === "confirmed") return switchNow(entry, true, confirm, text, locale);
      return;
    }
    failureToast(locale, code);
  }
}

/** Switches to `entry`, confirming first while this device is in a call or a share. */
export async function switchToAccount(
  entry: AccountSlotEntry,
  confirm: Confirm,
  text: AccountText,
  locale: Locale,
): Promise<void> {
  if (entry.active) return;
  const live = liveNow();
  if (live.inCall || live.stream !== null) {
    const answer = await confirm({
      title: text.confirm.call.title,
      description: text.confirm.call.body,
      confirmLabel: text.confirm.call.ok,
      cancelLabel: text.confirm.call.cancel,
      tone: "danger",
    });
    if (answer.status !== "confirmed") return;
    return switchNow(entry, true, confirm, text, locale);
  }
  return switchNow(entry, false, confirm, text, locale);
}

/**
 * Leaves an empty added account with `Back to {label}`: the host swaps back to
 * the other account and drops the empty slot. Nothing is asked, because the
 * slot holds no account yet. A slot whose earlier data Start fresh kept aside
 * is not dropped (the host refuses with `account_remove_has_old_data`): this
 * only switches back, so that old data stays for Recover data.
 */
export async function leaveAddedAccount(
  slot: string,
  returnSlot: string,
  label: string,
  locale: Locale,
): Promise<void> {
  beginSwitching(slot, label);
  try {
    const remaining = await accountsRemove(slot);
    if (remaining !== null) {
      applyAccounts(remaining);
      endSwitching();
    }
  } catch (error) {
    const code = commandErrorCode(error);
    if (code === "account_remove_has_old_data") {
      beginSwitching(returnSlot, label);
      try {
        await accountsSwitch(returnSlot, false);
      } catch (switchError) {
        endSwitching();
        failureToast(locale, commandErrorCode(switchError));
      }
      return;
    }
    endSwitching();
    failureToast(locale, code);
  }
}

/** Adds an empty account, handing it this account's look before the host swaps in. */
export async function addAccount(locale: Locale): Promise<void> {
  writeLookSeed(appearanceStore.getState().committed);
  beginSwitching("", "");
  try {
    await accountsAdd();
  } catch (error) {
    endSwitching();
    failureToast(locale, commandErrorCode(error));
  }
}

/**
 * Marks `entry` to open at the next start, or clears the mark. One slot carries it at most;
 * the host clears the others and answers the new list.
 */
export async function setAccountAutoOpen(
  entry: AccountSlotEntry,
  enabled: boolean,
  locale: Locale,
): Promise<void> {
  try {
    applyAccounts(await accountsSetAutoOpen(entry.slot, enabled));
  } catch (error) {
    failureToast(locale, commandErrorCode(error));
  }
}

/** Renames `entry` on this device; the host trims and validates it. */
export async function renameAccount(
  entry: AccountSlotEntry,
  label: string,
  text: AccountText,
  locale: Locale,
): Promise<boolean> {
  try {
    applyAccounts(await accountsRename(entry.slot, label));
    toast.show({ tone: "positive", title: text.rename.toast, owner: "accounts" });
    return true;
  } catch (error) {
    failureToast(locale, commandErrorCode(error));
    return false;
  }
}

/**
 * Removes `entry` after the shared destructive confirm. Data Start fresh kept
 * aside for the slot is deleted only after a second confirm that names it; a
 * notification unregister failure asks once more and then forces. Answers
 * whether it was removed (an active removal reloads the page).
 */
export async function removeAccount(
  entry: AccountSlotEntry,
  confirm: Confirm,
  text: AccountText,
  locale: Locale,
): Promise<boolean> {
  const name = accountLabel(entry, text);
  const first = await confirm({
    title: text.remove.title(name),
    titleWrap: true,
    description: text.remove.body,
    confirmLabel: text.remove.ok,
    tone: "danger",
  });
  if (first.status !== "confirmed") return false;
  let force = false;
  let discardOldData = false;
  for (;;) {
    beginSwitching(entry.slot, name);
    try {
      const remaining = await accountsRemove(entry.slot, force, discardOldData);
      if (remaining !== null) {
        applyAccounts(remaining);
        endSwitching();
        toast.show({ tone: "positive", title: text.remove.toast, owner: "accounts" });
      }
      return true;
    } catch (error) {
      endSwitching();
      const code = commandErrorCode(error);
      if (code === "account_remove_has_old_data" && !discardOldData) {
        const old = await confirm({
          title: text.remove.oldData.title(name),
          titleWrap: true,
          description: text.remove.oldData.body,
          confirmLabel: text.remove.oldData.ok,
          tone: "danger",
        });
        if (old.status !== "confirmed") return false;
        discardOldData = true;
        continue;
      }
      if (code === "account_remove_unregister_failed" && !force) {
        const again = await confirm({
          title: text.remove.offline,
          titleWrap: true,
          description: text.remove.body,
          confirmLabel: text.remove.ok,
          tone: "danger",
        });
        if (again.status !== "confirmed") return false;
        force = true;
        continue;
      }
      if (code === "account_remove_inactive") {
        toast.show({ tone: "info", title: text.remove.inactive, owner: "accounts" });
      } else {
        failureToast(locale, code);
      }
      return false;
    }
  }
}
