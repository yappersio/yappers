// #182: the friend's card above the composer. Send is a destructive-class confirm because it
// hands a copy of the conversation to the asking device; Decline says nothing to the requester.

import { History, LoaderCircle, Send } from "lucide-react";
import { useState } from "react";

import type { DmHistoryShareIncoming } from "../../../bridge/dmHistoryShareBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { useChatLockHides } from "../../chatLock/chatLockStore";
import { approvalState, rangeText } from "./model";
import { useHistoryShare, useHistoryShareStore, quietly } from "./store";

export function HistoryApprovalCard({
  accountId,
  peerAccountId,
  name,
}: {
  accountId: string;
  peerAccountId: string;
  name: string;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.messages.historyShare;
  // #173: a locked chat's approval waits for its open Locked chats session.
  const locked = useChatLockHides(`dm:${peerAccountId}`);
  const state = useHistoryShare(accountId, peerAccountId);
  const store = useHistoryShareStore();
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const incoming = state?.incoming ?? null;
  if (locked || incoming === null) return null;
  const step = approvalState(incoming);
  if (step === "stopped") return null;

  const send = async () => {
    const range = rangeText(text, incoming.days);
    const answer = await confirm({
      title: text.confirmTitle,
      description: text.confirmText(name, range),
      confirmLabel: text.confirmSend,
      tone: "danger",
      initialFocus: "cancel",
      action: async () => {
        await store.approve(accountId, peerAccountId, incoming.requestId);
        return { ok: true } as const;
      },
    });
    // A declined or stale confirmation leaves the row as it was.
    void answer;
    setBusy(false);
  };

  return (
    <section
      data-scope="history-share"
      data-part="card"
      data-state={step}
      aria-label={text.bellRow(name, rangeText(text, incoming.days))}
      className="hub-has-scope hub-scope-history-share hub-has-part hub-part-card"
    >
      <span
        data-scope="history-share"
        data-part="card-icon"
        aria-hidden="true"
        className="hub-has-scope hub-scope-history-share hub-has-part hub-part-card-icon"
      >
        {step === "sending" ? <LoaderCircle className="hub-spin" /> : <History />}
      </span>
      <div
        data-scope="history-share"
        data-part="card-copy"
        className="hub-has-scope hub-scope-history-share hub-has-part hub-part-card-copy"
      >
        <p
          data-type="body"
          data-scope="history-share"
          data-part="card-title"
          className="hub-has-scope hub-scope-history-share hub-has-part hub-part-card-title"
        >
          {step === "sending"
            ? text.sending
            : step === "sent"
              ? text.sent
              : text.bellRow(name, rangeText(text, incoming.days))}
        </p>
        {incoming.deviceAddedAtMs !== null && step === "pending" && (
          <p
            data-type="caption"
            data-scope="history-share"
            data-part="device-line"
            className="hub-has-scope hub-scope-history-share hub-has-part hub-part-device-line"
          >
            {text.deviceLine(durationText(incoming.deviceAddedAtMs, Date.now(), localeTag))}
          </p>
        )}
      </div>
      {step === "pending" && (
        <div
          data-scope="history-share"
          data-part="card-actions"
          className="hub-has-scope hub-scope-history-share hub-has-part hub-part-card-actions"
        >
          <HubButton
            type="button"
            variant="ghost"
            size="sm"
            onClick={() =>
              void quietly(store.decline(accountId, peerAccountId, incoming.requestId))
            }
          >
            {text.cardDecline}
          </HubButton>
          <HubButton
            type="button"
            variant="primary"
            size="sm"
            state={Boolean(busy) ? "busy" : "idle"}
            icon={<Send aria-hidden="true" />}
            onClick={() => {
              setBusy(true);
              void send();
            }}
          >
            {text.cardSend}
          </HubButton>
        </div>
      )}
      {step === "sending" && (
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          onClick={() => void quietly(store.stop(accountId, peerAccountId))}
        >
          {text.stop}
        </HubButton>
      )}
    </section>
  );
}

/** "3 hours", "2 days": a unit without "ago", whose wording the catalog owns. */
export function durationText(fromMs: number, nowMs: number, localeTag: string): string {
  const elapsed = Math.max(0, nowMs - fromMs);
  const units: Array<[Intl.NumberFormatOptions["unit"], number]> = [
    ["day", 86_400_000],
    ["hour", 3_600_000],
    ["minute", 60_000],
  ];
  const [unit, size] = units.find(([, size]) => elapsed >= size) ?? ["minute", 60_000];
  const value = Math.max(1, Math.round(elapsed / size));
  return new Intl.NumberFormat(localeTag, {
    style: "unit",
    unit,
    unitDisplay: "long",
  }).format(value);
}
