// FE-02: the messages this device's user sent that did not commit before the
// app quit or crashed come back into the send queues when the account is
// ready: the native store keeps them sealed on this device for the ready
// account (`bridge/pendingSendsBridge.ts`), and they return in the order they
// were written: queued records resume, while failed records and cancellation markers
// remain blocked for explicit Retry or Retry discard. The queues send little
// until the kept messages are back -- they start held -- so a kept row always
// goes out before a row written meanwhile; the read's end releases the queues,
// and so does its failure, so this session's rows still go. A row this version
// cannot read stays kept and is listed for the reader to discard if it ever
// stands in the way of a new message (`unreadableSends.ts`).

import { useEffect } from "react";

import { listPendingSends, type PendingSendRecord } from "../../bridge/pendingSendsBridge";
import { planHydration } from "../../state/sendIntents";
import type { SendQueue } from "../../state/sendQueue";
import { directSendQueue, type DirectSendTarget } from "../messages/directSendQueue";
import { scopedSendQueue, type ScopedSendTarget } from "../scopedSpaces/scopedSendQueue";

import { setUnreadableSends } from "./unreadableSends";

export interface DurableSendQueues {
  direct: SendQueue<DirectSendTarget>;
  scoped: SendQueue<ScopedSendTarget>;
}

export interface DurableSendSource {
  list(): Promise<PendingSendRecord[]>;
}

/** Where the rows that do not read are listed (tests pass their own). */
export type UnreadableSink = (requestIds: readonly string[]) => void;

/**
 * Puts `accountId`'s kept messages back into `queues`, unless `active` says the
 * account changed meanwhile. Unreadable rows stay in durable storage and go to
 * `unreadable`. The queues release when the read finishes or fails, unless the
 * account changed.
 */
export async function hydrateDurableSends(
  accountId: string,
  source: DurableSendSource,
  queues: DurableSendQueues,
  active: () => boolean,
  unreadable: UnreadableSink = setUnreadableSends,
): Promise<void> {
  try {
    await reloadDurableSends(accountId, source, queues, active, unreadable);
  } finally {
    if (active()) {
      queues.direct.release();
      queues.scoped.release();
    }
  }
}

async function reloadDurableSends(
  accountId: string,
  source: DurableSendSource,
  queues: DurableSendQueues,
  active: () => boolean,
  unreadable: UnreadableSink,
): Promise<void> {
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
    }),
  );
  queues.direct.hydrate(plan.direct);
  queues.scoped.hydrate(plan.space);
  unreadable(plan.unreadable);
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
  useEffect(() => {
    const queues = { direct: directSendQueue, scoped: scopedSendQueue };
    switchDurableSendAccount(accountId, queues);
    let current = true;
    void hydrateDurableSends(
      accountId,
      { list: listPendingSends },
      queues,
      () => current && queuedAccount === accountId,
    ).catch(() => undefined);
    return () => {
      current = false;
    };
  }, [accountId]);
}
