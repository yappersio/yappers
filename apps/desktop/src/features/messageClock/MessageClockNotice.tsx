// #37: the device clock warning on every route, desktop and mobile. The backend reports this
// device's clock offset against our servers or, without them, signed peer times
// (`getMessageClockNotice`, read at start and on every `messageClock` invalidation); from 10 s on,
// at most once a day, a warning toast says how far off it is, whether messages use the server's
// time meanwhile, and offers "How to fix": a small help dialog with this platform's steps to turn
// on automatic date and time. The app keeps working meanwhile.

import { useEffect, useState } from "react";

import { getMessageClockNotice } from "../../bridge/backend";
import { fullFromElsewhere, listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";

import { clockAmountParts, clockNoticeDue, clockPlatform } from "./messageClockModel";
import { accountStorage } from "../../shared/storage/scopedStorage";

const LAST_SHOWN_KEY = "hub.messageClock.noticeShownMs.v1";

function readLastShown(): number | null {
  try {
    const value = Number(accountStorage.getItem(LAST_SHOWN_KEY));
    return Number.isFinite(value) && value > 0 ? value : null;
  } catch {
    return null;
  }
}

function writeLastShown(atMs: number): void {
  try {
    accountStorage.setItem(LAST_SHOWN_KEY, String(atMs));
  } catch {
    // Not kept: the notice may show once more after a restart.
  }
}

export function MessageClockNotice({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.messages;
  const [helpOpen, setHelpOpen] = useState(false);
  const [detail, setDetail] = useState<string>(text.clockOffDetail);

  useEffect(() => {
    let alive = true;
    const read = async () => {
      let notice: Awaited<ReturnType<typeof getMessageClockNotice>>;
      try {
        notice = await getMessageClockNotice();
      } catch {
        return;
      }
      const now = Date.now();
      if (!alive || notice === null || !clockNoticeDue(notice.offsetMs, readLastShown(), now)) return;
      const offset = notice.offsetMs;
      writeLastShown(now);
      const parts = clockAmountParts(offset);
      const amount = text.clockAmount(parts.unit, parts.value);
      const description = notice.corrected ? text.clockOffDetail : text.clockOffUncorrected(amount);
      setDetail(description);
      toast.show({
        tone: "warning",
        title: text.clockOff(amount, offset > 0),
        description,
        dedupeKey: "message-clock",
        action: { label: text.clockHowToFix, onAction: () => setHelpOpen(true) },
      });
    };
    void read();
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (fullFromElsewhere(event) || event.scopes.some((scope) => scope.kind === "messageClock")) void read();
    }).then((stop) => { if (alive) unlisten = stop; else stop(); }, () => undefined);
    return () => { alive = false; unlisten?.(); };
  }, [accountId, text]);

  if (!helpOpen) return null;
  const platform = clockPlatform(globalThis.navigator?.userAgent ?? "");
  return (
    <HubDialog open onClose={() => setHelpOpen(false)} size="sm" title={text.clockFixTitle} closeLabel={messages.common.close}>
      <p data-scope="clock-help" data-part="lead" className="hub-has-scope hub-scope-clock-help hub-has-part hub-part-lead">{text.clockFixLead}</p>
      <p data-scope="clock-help" data-part="steps" data-selectable="" className="hub-has-scope hub-scope-clock-help hub-has-part hub-part-steps">
        {text.clockFixSteps[platform]}
      </p>
      <p data-type="caption" data-scope="clock-help" data-part="note" className="hub-has-scope hub-scope-clock-help hub-has-part hub-part-note">
        {detail}
      </p>
    </HubDialog>
  );
}
