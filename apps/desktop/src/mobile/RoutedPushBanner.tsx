// The phone's routed-wake banner (#156): while the app is in front and
// `accounts_list` reports a new `pushWaiting` account, a small line names it by
// label; a tap switches, and the close button hides that account's line until
// its next wake. The event the native tap dispatches carries no slot, so a tap
// switches only when exactly one inactive account is waiting.

import { useEffect, useRef, useState } from "react";

import {
  accountsList,
  accountsSwitch,
  type AccountSlotEntry,
} from "../bridge/accountsBridge";
import { commandErrorCode } from "../bridge/commandErrors";
import { commandErrorMessage } from "../i18n/commandErrors";
import { useI18n } from "../i18n/I18nProvider";
import { CloseIcon } from "../shared/ui/icons/HubIcons";
import { toast } from "../shared/ui/overlay/toast";
import { beginSwitching, endSwitching } from "../features/accounts/switchingStore";
import { accountLabel } from "../features/accounts/accountActions";
import { useMobileCopy } from "./mobileCopy";
import { routedNoticeLabel, routedTapAccount } from "./routedPush";

const POLL_MS = 15_000;

export function RoutedPushBanner() {
  const { locale, messages } = useI18n();
  const copy = useMobileCopy();
  const text = messages.accounts;
  const [notice, setNotice] = useState<AccountSlotEntry | null>(null);
  const known = useRef(new Set<string>());
  const suppressed = useRef(new Set<string>());
  const latest = useRef({ locale, text });
  latest.current = { locale, text };

  async function switchNow(entry: AccountSlotEntry): Promise<void> {
    const { locale: currentLocale, text: currentText } = latest.current;
    beginSwitching(entry.slot, accountLabel(entry, currentText));
    try {
      await accountsSwitch(entry.slot);
    } catch (error) {
      endSwitching();
      toast.show({
        tone: "danger",
        title: commandErrorMessage(currentLocale, commandErrorCode(error)),
        owner: "accounts",
      });
    }
  }
  const switchRef = useRef(switchNow);
  switchRef.current = switchNow;

  useEffect(() => {
    let alive = true;
    function read(fromTap: boolean): void {
      void accountsList().then((entries) => {
        if (!alive) return;
        const waiting = entries.filter((entry) => !entry.active && entry.pushWaiting);
        const slots = new Set(waiting.map((entry) => entry.slot));
        for (const slot of [...suppressed.current]) if (!slots.has(slot)) suppressed.current.delete(slot);
        if (fromTap) {
          const tapped = routedTapAccount(entries);
          if (tapped !== null) {
            void switchRef.current(tapped);
            return;
          }
        }
        const fresh = waiting.filter((entry) => !known.current.has(entry.slot) && !suppressed.current.has(entry.slot));
        known.current = slots;
        if (fresh.length > 0) setNotice((current) => current ?? fresh[0] ?? null);
        else setNotice((current) => current !== null && slots.has(current.slot) ? current : null);
      }).catch(() => undefined);
    }
    read(false);
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") read(false);
    }, POLL_MS);
    const visible = () => {
      if (document.visibilityState === "visible") read(false);
    };
    const tapped = () => read(true);
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("focus", visible);
    window.addEventListener("hub:notification-click", tapped);
    return () => {
      alive = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", visible);
      window.removeEventListener("focus", visible);
      window.removeEventListener("hub:notification-click", tapped);
    };
  }, []);

  if (notice === null) return null;
  // A routed notice names the local label only; a display name never reaches it.
  const label = routedNoticeLabel(notice);
  const line = label === null ? text.notice.other : text.notice.activity(label);
  return (
    <div data-scope="accounts" data-part="routed-banner" data-routed-push-banner=""
      role="status"
      className="hub-has-scope hub-scope-accounts hub-has-part hub-part-routed-banner mobile-routed-banner"
    >
      <button type="button" className="mobile-routed-banner-open"
        onClick={() => void switchRef.current(notice)}
      >
        {line}
      </button>
      <button type="button" className="mobile-routed-banner-close"
        aria-label={copy.close}
        onClick={() => {
          suppressed.current.add(notice.slot);
          setNotice(null);
        }}
      >
        <CloseIcon aria-hidden="true" size={20} />
      </button>
    </div>
  );
}
