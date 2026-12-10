// "Bring back to chat" (2026-12-10): a Yapp started long ago sits far up a busy chat, and sending it
// again would start a NEW instance. Bringing it back is an ordinary text message that replies to the
// Yapp's own message ("Let's continue Chess"), so no wire format is new: every reader's reply quote
// recognises a reply whose target is a Yapp instance and shows the compact Yapp card
// (`YappReplyQuote.tsx`). Pure model, the one-a-minute guard and the send; the UI is in
// `yappBringBackUi.tsx`.

import { createStore, type StoreApi } from "zustand/vanilla";

import { scopedSendPacing, type ScopedSendPace, type ScopedSendPacing } from "../../bridge/scopedModerationBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ComposerReply } from "../composer/replyModel";
import { directSendKey, directSendQueue, type DirectSendTarget } from "../messages/directSendQueue";
import { composerPacingOf, composerWait } from "../scopedSpaces/scopedPacingModel";
import { scopedSendKey, scopedSendQueue, type ScopedSendTarget } from "../scopedSpaces/scopedSendQueue";
import { threadScopeId } from "../scopedSpaces/threads/threadModel";
import type { MyYappSession } from "../../bridge/myYappSessionsBridge";
import type { WebxdcAnyInstance } from "../../bridge/webxdcBridge";
import { shownYappName } from "./yappName";
import type { WebxdcChat } from "./webxdcStore";

/** One bring-back per instance per person per minute. */
export const BRING_BACK_INTERVAL_MS = 60_000;

/** The Yapp message a bring-back answers, in the chat it lives in. */
export type BringBackTarget =
  | {
      kind: "dm";
      accountId: string;
      peerAccountId: string;
      /** The DM carrying the Yapp: what the reply passes as `replyTo`. */
      deliveryId: string;
      instance: string;
      /** The Yapp's name as the chrome shows it. */
      name: string;
      authorAccountId: string;
      authorName: string;
    }
  | {
      kind: "channel";
      accountId: string;
      spaceId: string;
      channelId: string;
      /** The thread (its anchor) the Yapp message sits in. */
      thread?: string;
      /** The message's create operation: what the reply passes as `replyTo`. */
      operationId: string;
      instance: string;
      name: string;
      authorAccountId: string;
      authorName: string;
    };

type WebxdcCopy = Pick<MessageCatalog["webxdc"], "bringBackMessage">;

/** The conversation key the chat's composer attaches under: it takes replies only while writable. */
export function bringBackComposerKey(target: BringBackTarget): string {
  return target.kind === "dm"
    ? directSendKey(target.accountId, target.peerAccountId)
    : scopedSendKey(
        target.spaceId,
        target.thread === undefined ? target.channelId : threadScopeId(target.channelId, target.thread),
      );
}

/** The reply the message carries: the Yapp's own message, as the composer's "Replying to" would hold it. */
export function bringBackReply(target: BringBackTarget): ComposerReply {
  const own = target.authorAccountId === target.accountId;
  return {
    targetId: target.kind === "dm" ? target.deliveryId : target.operationId,
    authorAccountId: target.authorAccountId,
    authorName: own ? "" : target.authorName,
    own,
    excerpt: "",
    hasAttachments: true,
  };
}

/** What goes out: the generated, localized text and the chat's own send target, answering the Yapp's message. */
export type BringBackPlan =
  | { kind: "dm"; target: DirectSendTarget; text: string }
  | { kind: "channel"; target: ScopedSendTarget; text: string };

export function buildBringBack(target: BringBackTarget, copy: WebxdcCopy): BringBackPlan {
  const text = copy.bringBackMessage(target.name);
  const replyTo = bringBackReply(target);
  if (target.kind === "dm") {
    return { kind: "dm", target: { accountId: target.accountId, peerAccountId: target.peerAccountId, replyTo }, text };
  }
  return {
    kind: "channel",
    target: {
      spaceId: target.spaceId,
      channelId: target.channelId,
      ...(target.thread === undefined ? {} : { thread: target.thread }),
      replyTo,
    },
    text,
  };
}

// -- Targets from the places that offer the action -------------------------------------------------

/** The open Yapp's target (the pane's header); null for an app room, which has no message to answer. */
export function bringBackTargetOfRunner(
  accountId: string,
  chat: WebxdcChat,
  instance: WebxdcAnyInstance,
  senderName: string,
): BringBackTarget | null {
  const base = {
    accountId,
    instance: instance.instance,
    name: shownYappName(instance.manifestName.trim() || instance.bundleFileName),
    authorAccountId: instance.createdBy,
    authorName: senderName,
  };
  if (chat.kind === "dm" && "deliveryId" in instance) {
    return { kind: "dm", peerAccountId: chat.peerAccountId, deliveryId: instance.deliveryId, ...base };
  }
  if (chat.kind === "channel" && "operationId" in instance) {
    return { kind: "channel", spaceId: chat.roomId, channelId: chat.channelId, operationId: instance.operationId, ...base };
  }
  return null;
}

/** A My Yapps row's target; null for an app room or a session without its message. */
export function bringBackTargetOfSession(accountId: string, session: MyYappSession): BringBackTarget | null {
  if (session.messageId === null || session.needsNewer) return null;
  const base = {
    accountId,
    instance: session.instance,
    name: shownYappName(session.manifestName),
    authorAccountId: session.createdBy,
    authorName: "",
  };
  const place = session.place;
  if (place.kind === "dm") {
    return { kind: "dm", peerAccountId: place.peerAccountId, deliveryId: session.messageId, ...base };
  }
  if (place.appRoom) return null;
  return { kind: "channel", spaceId: place.roomId, channelId: place.channelId, operationId: session.messageId, ...base };
}

// -- The one-a-minute guard ---------------------------------------------------------------------------

export interface BringBackThrottle {
  /** Subscribe through `store`; the map holds when each instance was last brought back. */
  store: StoreApi<{ last: Readonly<Record<string, number>> }>;
  /** How long until `instance` may be brought back again by `accountId`; 0 when it may be now. */
  waitMs(accountId: string, instance: string, now: number): number;
  /** Takes the minute at once, so a second press while the first is still sending is refused. */
  reserve(accountId: string, instance: string, now: number): void;
  /** Gives the minute back when the send was refused before it left (a slow mode wait). */
  release(accountId: string, instance: string): void;
}

export function createBringBackThrottle(intervalMs: number = BRING_BACK_INTERVAL_MS): BringBackThrottle {
  const store = createStore<{ last: Readonly<Record<string, number>> }>()(() => ({ last: {} }));
  const keyOf = (accountId: string, instance: string) => `${accountId}:${instance}`;
  return {
    store,
    waitMs(accountId, instance, now) {
      const last = store.getState().last[keyOf(accountId, instance)];
      return last === undefined ? 0 : Math.max(0, last + intervalMs - now);
    },
    reserve(accountId, instance, now) {
      const last: Record<string, number> = {};
      // Bounded: whatever is older than the interval is forgotten.
      for (const [key, at] of Object.entries(store.getState().last)) if (at + intervalMs > now) last[key] = at;
      last[keyOf(accountId, instance)] = now;
      store.setState({ last });
    },
    release(accountId, instance) {
      const last = { ...store.getState().last };
      delete last[keyOf(accountId, instance)];
      store.setState({ last });
    },
  };
}

/** The app's guard. */
export const bringBackThrottle: BringBackThrottle = createBringBackThrottle();

// -- The send -------------------------------------------------------------------------------------------

export type BringBackOutcome =
  | { status: "sent" }
  | { status: "throttled"; waitMs: number }
  | { status: "paced"; wait: { pace: ScopedSendPace; leftMs: number; untilMs: number } };

export interface BringBackDeps {
  now(): number;
  throttle: BringBackThrottle;
  pacing(spaceId: string, channelId: string): Promise<ScopedSendPacing>;
  enqueueDirect(target: DirectSendTarget, text: string): void;
  enqueueChannel(target: ScopedSendTarget, text: string): void;
}

const defaultDeps: BringBackDeps = {
  now: () => Date.now(),
  throttle: bringBackThrottle,
  pacing: scopedSendPacing,
  enqueueDirect: (target, text) => void directSendQueue.enqueue(target, text),
  enqueueChannel: (target, text) => void scopedSendQueue.enqueue(target, text),
};

/**
 * Sends the bring-back message. A second one for the same instance within a minute is refused; so is
 * one a channel's slow mode, rate limit or wait would leave without effect (read as the composer reads
 * it), and a refusal never takes the minute. A pacing read that fails sends: the backend decides.
 */
export async function bringBackToChat(
  target: BringBackTarget,
  copy: WebxdcCopy,
  deps: BringBackDeps = defaultDeps,
): Promise<BringBackOutcome> {
  const now = deps.now();
  const waitMs = deps.throttle.waitMs(target.accountId, target.instance, now);
  if (waitMs > 0) return { status: "throttled", waitMs };
  deps.throttle.reserve(target.accountId, target.instance, now);
  if (target.kind === "channel") {
    const pacing = await deps.pacing(target.spaceId, target.channelId).then(composerPacingOf, () => null);
    const checkedAt = deps.now();
    const wait = pacing === null ? null : composerWait(pacing, checkedAt);
    if (wait !== null) {
      deps.throttle.release(target.accountId, target.instance);
      return { status: "paced", wait: { pace: wait.pace, leftMs: wait.untilMs - checkedAt, untilMs: wait.untilMs } };
    }
  }
  const plan = buildBringBack(target, copy);
  if (plan.kind === "dm") deps.enqueueDirect(plan.target, plan.text);
  else deps.enqueueChannel(plan.target, plan.text);
  return { status: "sent" };
}
