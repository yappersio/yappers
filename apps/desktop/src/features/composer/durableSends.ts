// FE-02: the messages this device's user sent that did not commit before the
// app quit or crashed come back into the send queues when the account is
// ready: the native store keeps them sealed on this device for the ready
// account (`bridge/pendingSendsBridge.ts`), and they return in the order they
// were written, held for explicit Retry or Discard. A surviving Queued record may be a
// cancellation whose native deletion and failure mark both failed; it cannot auto-send. When
// another account becomes the ready one, the queues forget the previous
// account's rows first, so nothing of one account is shown or sent under
// another. The queues send nothing until that reload ends -- they start held,
// and an account switch holds them again -- so a kept row always goes out
// before a row written meanwhile; the reload's end releases this session's work, and so does
// its failure, so this session's rows still go.

import { useEffect } from "react";

import {
  discardPendingSend,
  listPendingSends,
  type PendingSendRecord,
} from "../../bridge/pendingSendsBridge";
import { planHydration } from "../../state/sendIntents";
import type { SendQueue } from "../../state/sendQueue";
import { directSendQueue, type DirectSendTarget } from "../messages/directSendQueue";
import { scopedSendQueue, type ScopedSendTarget } from "../scopedSpaces/scopedSendQueue";

export interface DurableSendQueues {
  direct: SendQueue<DirectSendTarget>;
  scoped: SendQueue<ScopedSendTarget>;
}

export interface DurableSendSource {
  list(): Promise<PendingSendRecord[]>;
  discard(requestId: string): Promise<unknown>;
}

/**
 * Puts `accountId`'s kept messages back into `queues`, unless `active` says the
 * account changed meanwhile; a kept row that does not read is dropped. Then
 * releases the queues -- also when the list failed -- unless the account
 * changed, whose own reload releases them.
 */
export async function hydrateDurableSends(
  accountId: string,
  source: DurableSendSource,
  queues: DurableSendQueues,
  active: () => boolean,
): Promise<void> {
  try {
    await reloadDurableSends(accountId, source, queues, active);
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
      ...(intent.replyTo === undefined ? {} : { replyTo: intent.replyTo }),
      ...(intent.mentions === undefined ? {} : { mentions: intent.mentions }),
    }),
  );
  queues.direct.hydrate(plan.direct);
  queues.scoped.hydrate(plan.space);
  for (const requestId of plan.unreadable) void source.discard(requestId).catch(() => undefined);
}

/** The account whose rows the queues hold. */
let queuedAccount: string | null = null;

/**
 * Forgets the queues' rows and holds them when `accountId` is not the account
 * they hold (pure over `queues`); the reload for `accountId` releases them.
 */
export function switchDurableSendAccount(accountId: string, queues: DurableSendQueues): void {
  if (queuedAccount === accountId) return;
  queues.direct.hold();
  queues.scoped.hold();
  if (queuedAccount !== null) {
    queues.direct.reset();
    queues.scoped.reset();
  }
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
      { list: listPendingSends, discard: discardPendingSend },
      queues,
      () => current && queuedAccount === accountId,
    ).catch(() => undefined);
    return () => {
      current = false;
    };
  }, [accountId]);
}
