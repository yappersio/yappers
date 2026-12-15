// FE-02: the messages this device's user sent that did not commit before the
// app quit or crashed come back into the send queues when the account is
// ready: the native store keeps them sealed on this device for the ready
// account (`bridge/pendingSendsBridge.ts`), and they return in the order they
// were written: queued records resume, while failed records and cancellation markers
// remain blocked for explicit Retry or Retry discard. A failed read holds
// dispatch, but the queues can still save new messages while waiting.

import { useEffect } from "react";

import { listPendingSends, markPendingSend, type PendingSendRecord } from "../../bridge/pendingSendsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { planHydration } from "../../state/sendIntents";
import type { SendQueue } from "../../state/sendQueue";
import { directSendQueue, type DirectSendTarget } from "../messages/directSendQueue";
import { scopedSendQueue, type ScopedSendTarget } from "../scopedSpaces/scopedSendQueue";

import { offerUnreadableSendsRecovery, setUnreadableSends } from "./unreadableSends";

export interface DurableSendQueues {
  direct: SendQueue<DirectSendTarget>;
  scoped: SendQueue<ScopedSendTarget>;
}

export interface DurableSendSource {
  list(): Promise<PendingSendRecord[]>;
  markUnreadable?(requestId: string): Promise<unknown>;
}

/** Where the rows that do not read are listed (tests pass their own). */
export type UnreadableSink = (requestIds: readonly string[]) => void;

/**
 * Puts `accountId`'s kept messages back into `queues`, unless `active` says the
 * account changed meanwhile. Unreadable rows stay in durable storage and go to
 * `unreadable`. Only a successful read for the current account permits dispatch.
 */
export async function hydrateDurableSends(
  accountId: string,
  source: DurableSendSource,
  queues: DurableSendQueues,
  active: () => boolean,
  unreadable: UnreadableSink = setUnreadableSends,
): Promise<void> {
  queues.direct.hold();
  queues.scoped.hold();
  const records = await source.list();
  if (!active()) return;
  const plan = planHydration<DirectSendTarget, ScopedSendTarget>(
    records,
    (intent) => ({
      accountId,
      peerAccountId: intent.peerAccountId,
      ...(intent.replyTo === undefined ? {} : { replyTo: intent.replyTo }),
    }),
    (intent) => ({
      spaceId: intent.spaceId,
      channelId: intent.channelId,
      ...(intent.thread === undefined ? {} : { thread: intent.thread }),
      ...(intent.replyTo === undefined ? {} : { replyTo: intent.replyTo }),
      ...(intent.mentions === undefined ? {} : { mentions: intent.mentions }),
      ...(intent.references === undefined ? {} : { references: intent.references }),
      ...(intent.channelsChecked && { channelsChecked: true }),
    }),
  );
  queues.direct.hydrate(plan.direct);
  queues.scoped.hydrate(plan.space);
  queues.direct.release();
  queues.scoped.release();
  unreadable(plan.unreadable);
  if (plan.unreadable.length && source.markUnreadable) {
    const failed = new Set(records.filter(row => row.intent && row.errorCode === "send_unreadable").map(row => row.requestId));
    for (const id of plan.unreadable) {
      if (!active()) return;
      if (!failed.has(id)) await source.markUnreadable(id).catch(() => undefined);
    }
  }
}

/** The account whose rows the queues hold. */
let queuedAccount: string | null = null;

/**
 * Holds the queues when `accountId` is not the account they hold (pure over
 * `queues`); the hydration for `accountId` releases them. A swap never gets
 * here with another account's rows: the page reload starts them empty.
 */
export function switchDurableSendAccount(accountId: string, queues: DurableSendQueues): void {
  if (queuedAccount === accountId) return;
  setUnreadableSends([]);
  queues.direct.hold();
  queues.scoped.hold();
  queuedAccount = accountId;
}

/** The ready account's kept messages, put back into the send queues on every route. */
export function useDurableSendsOwner(accountId: string): void {
  const { messages } = useI18n();
  useEffect(() => {
    const queues = { direct: directSendQueue, scoped: scopedSendQueue };
    switchDurableSendAccount(accountId, queues);
    let current = true;
    const active = () => current && queuedAccount === accountId;
    let warning: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = () => {
      if (!active()) return;
      clearTimeout(timer);
      if (warning) toast.dismiss(warning);
      const source = {
        list: listPendingSends,
        markUnreadable: (id: string) => markPendingSend(id, true, "send_unreadable"),
      };
      void hydrateDurableSends(accountId, source, queues, active, ids => {
        setUnreadableSends(ids);
        if (ids.length) offerUnreadableSendsRecovery("send_unreadable", messages.composer.unreadableSends);
      }).catch(() => {
        if (!active()) return;
        warning = toast.show({
          title: messages.composer.pendingLoadFailed, owner: "composer", tone: "danger", duration: "persistent",
          action: { label: messages.common.retry, onAction: load },
        });
        timer = setTimeout(load, 30_000);
      });
    };
    load();
    return () => {
      current = false;
      clearTimeout(timer);
      if (warning) toast.dismiss(warning);
    };
  }, [accountId, messages]);
}
