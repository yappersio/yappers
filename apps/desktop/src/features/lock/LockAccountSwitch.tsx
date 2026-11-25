// The lock screen's quiet way out of a forgotten password (#156): with more
// than one account, a small control at the screen's foot lists the others by
// label and avatar only and switches. It never moves the card, and its own
// confirmation stays inside the lock layer: the app's confirm host is hidden
// behind the lock, so a call in progress asks here instead.

import { useEffect, useRef, useState } from "react";

import {
  accountsSwitch,
  type AccountSlotEntry,
} from "../../bridge/accountsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import type { Locale } from "../../i18n/locale";
import type { MessageCatalog } from "../../i18n/types";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { AccountChoiceMenu } from "../accounts/AccountChoiceMenu";
import { accountLabel } from "../accounts/accountActions";
import { beginSwitching, endSwitching } from "../accounts/switchingStore";
import { liveNow } from "./lockCallRuntime";

type AccountText = MessageCatalog["accounts"];

export interface LockAccountSwitchProps {
  entries: readonly AccountSlotEntry[];
  text: AccountText;
  locale: Locale;
}

/** The lock screen's account control; nothing renders until a second account exists. */
export function LockAccountSwitch({ entries, text, locale }: LockAccountSwitchProps) {
  const [pending, setPending] = useState<AccountSlotEntry | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const stay = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (pending !== null) stay.current?.focus({ preventScroll: true });
  }, [pending]);

  if (entries.length < 2) return null;

  async function switchTo(entry: AccountSlotEntry, force: boolean): Promise<void> {
    setPending(null);
    setNote(null);
    setBusy(true);
    beginSwitching(entry.slot, accountLabel(entry, text));
    try {
      await accountsSwitch(entry.slot, force);
    } catch (error) {
      endSwitching();
      setNote(commandErrorMessage(locale, commandErrorCode(error)));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div data-scope="lock" data-part="switch" className="hub-has-scope hub-scope-lock hub-has-part hub-part-switch">
      <AccountChoiceMenu
        label={text.menu.switch}
        entries={entries}
        text={text}
        placement="above"
        onSelect={(entry) => {
          if (entry.active || busy) return;
          const live = liveNow();
          if (live.inCall || live.stream !== null) {
            setPending(entry);
            return;
          }
          void switchTo(entry, false);
        }}
      />
      {note !== null && (
        <p role="status" data-scope="lock" data-part="switch-note"
          className="hub-has-scope hub-scope-lock hub-has-part hub-part-switch-note"
        >
          {note}
        </p>
      )}
      {pending !== null && (
        <div role="alertdialog" aria-modal="true" aria-label={text.confirm.call.title}
          data-scope="lock" data-part="switch-confirm"
          className="hub-has-scope hub-scope-lock hub-has-part hub-part-switch-confirm"
        >
          <p data-type="body">{text.confirm.call.title}</p>
          <p data-type="meta">{text.confirm.call.body}</p>
          <div className="hub-scope-lock hub-part-switch-confirm-actions">
            <HubButton ref={stay} variant="secondary" onClick={() => setPending(null)}>
              {text.confirm.call.cancel}
            </HubButton>
            <HubButton variant="danger" onClick={() => void switchTo(pending, true)}>
              {text.confirm.call.ok}
            </HubButton>
          </div>
        </div>
      )}
    </div>
  );
}
