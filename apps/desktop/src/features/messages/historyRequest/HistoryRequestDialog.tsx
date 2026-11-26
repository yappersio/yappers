// #182: the requester's range chooser and its progress/result steps. Closing never cancels a
// waiting ask; only Stop (which forgets the outgoing row) ends a pull that is under way.

import { CheckCircle2, ShieldAlert } from "lucide-react";
import { useEffect, useState } from "react";

import type { DmHistoryShareOutgoing } from "../../../bridge/dmHistoryShareBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubChoiceCards } from "../../../shared/ui/primitive/HubChoiceCards";
import { HubStatusDialog } from "../../../shared/ui/overlay/HubStatusDialog";
import {
  HISTORY_SHARE_RANGES,
  type HistoryShareDialogStep,
  type HistoryShareRange,
  dialogStep,
  progressText,
  rangeText,
} from "./model";
import { useHistoryShare, useHistoryShareStore, quietly } from "./store";

export function HistoryRequestDialog({
  open,
  onClose,
  accountId,
  peerAccountId,
  name,
}: {
  open: boolean;
  onClose(): void;
  accountId: string;
  peerAccountId: string;
  name: string;
}) {
  const { messages } = useI18n();
  const text = messages.messages.historyShare;
  const state = useHistoryShare(accountId, peerAccountId, open);
  const store = useHistoryShareStore();
  const [days, setDays] = useState<HistoryShareRange>(30);
  const [busy, setBusy] = useState(false);
  const step = dialogStep(state?.outgoing ?? null, Date.now());
  // "Ask again" starts from the range the stored row used, when the UI offered it.
  const storedDays = state?.outgoing?.days;
  useEffect(() => {
    if (storedDays === undefined) return;
    if (HISTORY_SHARE_RANGES.includes(storedDays as HistoryShareRange)) {
      setDays(storedDays as HistoryShareRange);
    }
  }, [storedDays]);

  const ask = async () => {
    setBusy(true);
    try {
      await store.ask(accountId, peerAccountId, days);
    } catch {
      // The store already put the failure in a toast.
    } finally {
      setBusy(false);
    }
  };

  const options = HISTORY_SHARE_RANGES.map((value) => ({
    value: String(value),
    label: rangeText(text, value),
  }));

  const stage =
    step === "choose"
      ? {
          step: "",
          stageContent: (
            <div
              data-scope="history-share"
              data-part="chooser"
              className="hub-has-scope hub-scope-history-share hub-has-part hub-part-chooser"
            >
              <HubChoiceCards
                legend={text.rangeLegend}
                variant="compact"
                options={options}
                value={String(days)}
                onValueChange={(value) => setDays(Number(value) as HistoryShareRange)}
              />
              <p
                data-type="caption"
                data-scope="history-share"
                data-part="choose-line"
                className="hub-has-scope hub-scope-history-share hub-has-part hub-part-choose-line"
              >
                {text.chooseLine(name)}
              </p>
            </div>
          ),
        }
      : step === "done"
        ? {
            step: "",
            result: (
              <span
                data-scope="history-share"
                data-part="result"
                data-tone="success"
                className="hub-has-scope hub-scope-history-share hub-has-part hub-part-result"
              >
                <CheckCircle2 aria-hidden="true" focusable={false} />
                {text.done}
              </span>
            ),
          }
        : step === "ended" || step === "noAnswer"
          ? {
              step: "",
              result: (
                <span
                  data-scope="history-share"
                  data-part="result"
                  data-tone="quiet"
                  className="hub-has-scope hub-scope-history-share hub-has-part hub-part-result"
                >
                  <ShieldAlert aria-hidden="true" focusable={false} />
                  {step === "ended" ? text.ended : text.noAnswer}
                </span>
              ),
            }
          : {
              step:
                step === "waiting"
                  ? text.waiting(name)
                  : step === "getting"
                    ? gettingLine(state?.outgoing ?? null, text)
                    : "",
            };

  const footer =
    step === "choose" ? (
      <>
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {messages.common.close}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          state={Boolean(busy) ? "busy" : "idle"}
          onClick={() => void ask()}
        >
          {text.ask(name)}
        </HubButton>
      </>
    ) : step === "waiting" ? (
      <HubButton type="button" variant="secondary" onClick={onClose}>
        {messages.common.close}
      </HubButton>
    ) : step === "getting" ? (
      <HubButton
        type="button"
        variant="secondary"
        onClick={() => void quietly(store.cancel(accountId, peerAccountId))}
      >
        {text.stop}
      </HubButton>
    ) : step === "done" ? (
      <HubButton type="button" variant="primary" onClick={onClose}>
        {text.doneButton}
      </HubButton>
    ) : (
      <>
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {messages.common.close}
        </HubButton>
        <HubButton
          type="button"
          variant="primary"
          state={Boolean(busy) ? "busy" : "idle"}
          onClick={() => void ask()}
        >
          {text.askAgain}
        </HubButton>
      </>
    );

  return (
    <HubStatusDialog
      open={open}
      onClose={onClose}
      title={text.drawerRow}
      closeLabel={messages.common.close}
      tip={
        step === "choose"
          ? { label: text.tipLabel, children: text.tip(name) }
          : undefined
      }
      footer={footer}
      {...stage}
    />
  );
}

function gettingLine(
  outgoing: DmHistoryShareOutgoing | null,
  text: {
    getting(done: number, total: number | null): string;
  },
): string {
  if (outgoing === null) return "";
  const { done, total } = progressText(outgoing.imported, outgoing.estimate);
  return text.getting(done, total);
}

