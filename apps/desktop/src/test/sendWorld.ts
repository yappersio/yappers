// A test world for the send queue (G0): the real desktop modules from the composer's draft to the
// Tauri boundary -- `conversationDrafts`, `textSend`, the composers' send flows, the queues with
// their native durability and intent writer, `sendScoped`, the hydration of a restart -- over a fake
// native side reached through `invoke`: the device's kept sends (which can commit and still report
// a failure, or refuse to discard), the send commands (a committed request answers with its
// message) and the Space's channel list. The test file mocks `@tauri-apps/api/core`'s `invoke`
// with `vi.fn()` and calls `installNative()` in `beforeEach`.

import { invoke } from "@tauri-apps/api/core";
import { vi } from "vitest";

import { listPendingSends, type PendingSendRecord } from "../bridge/pendingSendsBridge";
import { createConversationDrafts, freeDraft } from "../features/composer/conversationDrafts";
import { hydrateDurableSends } from "../features/composer/durableSends";
import { createTextSends } from "../features/composer/textSend";
import { pickedReplacement } from "../features/composer/useMentionSuggest";
import { findChannelToken } from "../features/composer/channelModel";
import type { ComposerReply } from "../features/composer/replyModel";
import { directSendDependencies, directSendDurability, sendDirect, type DirectSendTarget } from "../features/messages/directSendQueue";
import { directTextSendFlow } from "../features/messages/directTextSend";
import { scopedSendDependencies, scopedSendDurability, sendScoped, type ScopedSendTarget } from "../features/scopedSpaces/scopedSendQueue";
import { scopedSpaceQueryStore } from "../features/scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey } from "../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedTextSendFlow } from "../features/scopedSpaces/scopedTextSend";
import { decodeSendIntent, type SpaceReference } from "../state/sendIntents";
import { createSendQueue, type SendQueue } from "../state/sendQueue";

export const ACCOUNT = "a".repeat(64);
export const PEER = "c".repeat(64);
export const SPACE = "d".repeat(64);
export const NEWS = "1".repeat(64);
export const STAFF = "2".repeat(64);
export const CHANNEL = "e".repeat(64);

export interface SentMessage {
  command: "scoped" | "direct";
  conversation: string;
  text: string;
  references: SpaceReference[];
  mentions: string[];
  replyTo: string | null;
  requestId: string;
}

export interface Gate {
  promise: Promise<void>;
  resolve(): void;
  reject(error: unknown): void;
}

function gate(): Gate {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

export const native = {
  rows: [] as PendingSendRecord[],
  sends: [] as SentMessage[],
  committed: new Map<string, unknown>(),
  /** Writes wait for this while set. */
  gate: null as null | Gate,
  refuse: null as null | { code: string },
  /** The next write commits and still reports a failure (its answer is lost). */
  commitThenFail: false,
  discardFails: false,
  /** The Space's channels as the native side lists them; null: the list cannot be read. */
  channels: null as null | { channelId: string; name: string; isPrivate: boolean }[],
  channelReads: 0,
  /** Sends wait for this while set. */
  sendGate: null as null | Gate,
};

export function holdWrites() {
  native.gate = gate();
  return native.gate;
}

export function channelSummary(channel: { channelId: string; name: string; isPrivate: boolean }) {
  return {
    ...channel, mode: "read_write", channelType: "text", unreadCount: 0, categoryId: null, topic: null,
    icon: null, pinnedCount: 0, removedMemberMayRead: false,
  };
}

/** The Space's channel list as this session last read it (not read at all: `forgetChannels`). */
export function knowChannels(channels: { channelId: string; name: string; isPrivate: boolean }[]) {
  scopedSpaceQueryStore.setState((state) => ({
    entries: {
      ...state.entries,
      [scopedChannelsKey(SPACE)]: {
        kind: "channels", spaceId: SPACE, status: "ready", requestGeneration: 1, errorCode: null, categories: [],
        channels: channels.map(channelSummary),
      } as never,
    },
  }));
}

export function forgetChannels() {
  scopedSpaceQueryStore.setState((state) => {
    const entries = { ...state.entries };
    delete entries[scopedChannelsKey(SPACE)];
    return { entries };
  });
}

export function installNative() {
  native.rows = [];
  native.sends = [];
  native.committed = new Map();
  native.gate = null;
  native.refuse = null;
  native.commitThenFail = false;
  native.discardFails = false;
  native.channels = null;
  native.channelReads = 0;
  native.sendGate = null;
  forgetChannels();
  vi.mocked(invoke).mockReset().mockImplementation(async (command: string, args?: unknown) => {
    const input = (args ?? {}) as Record<string, unknown>;
    switch (command) {
      case "pending_sends_put": {
        if (native.gate !== null) await native.gate.promise;
        if (native.refuse !== null) throw native.refuse;
        // A request kept already changes nothing.
        if (!native.rows.some((row) => row.requestId === input.requestId) && !native.committed.has(input.requestId as string)) {
          native.rows.push({ requestId: input.requestId as string, intent: input.intent as string, state: "queued", errorCode: null, createdAtMs: 1 });
        }
        if (native.commitThenFail) {
          native.commitThenFail = false;
          throw { code: "pending_send_storage_failed" };
        }
        return null;
      }
      case "pending_sends_list":
        return native.rows.map((row) => ({ ...row }));
      case "pending_sends_mark": {
        const row = native.rows.find((held) => held.requestId === input.requestId);
        if (row !== undefined) {
          row.state = input.failed === true ? "failed" : "queued";
          row.errorCode = (input.errorCode as string | null) ?? null;
        }
        return row !== undefined;
      }
      case "pending_sends_discard": {
        if (native.discardFails) throw { code: "pending_send_storage_failed" };
        const before = native.rows.length;
        native.rows = native.rows.filter((row) => row.requestId !== input.requestId);
        return native.rows.length !== before;
      }
      case "scoped_space_channels": {
        native.channelReads += 1;
        if (native.channels === null) throw { code: "scoped_storage_unavailable" };
        return { channels: native.channels.map(channelSummary), categories: [] };
      }
      case "scoped_send_message":
      case "send_direct_message": {
        if (native.sendGate !== null) await native.sendGate.promise;
        const requestId = input.requestId as string;
        if (native.committed.has(requestId)) return native.committed.get(requestId);
        const scoped = command === "scoped_send_message";
        native.sends.push({
          command: scoped ? "scoped" : "direct",
          conversation: scoped ? `${input.channelId as string}${input.thread === undefined ? "" : `/${input.thread as string}`}` : (input.peerAccountId as string),
          text: input.text as string,
          references: (input.references as SpaceReference[] | undefined) ?? [],
          mentions: (input.mentions as string[] | undefined) ?? [],
          replyTo: (input.replyTo as string | null | undefined) ?? null,
          requestId,
        });
        native.rows = native.rows.filter((row) => row.requestId !== requestId);
        const index = native.sends.length.toString(16);
        const answer = scoped
          ? { messageId: index.padStart(64, "0"), operationId: index.padStart(64, "f") }
          : {
              accountId: ACCOUNT, peerAccountId: input.peerAccountId, revision: 1, snapshot: null,
              deliveryId: index.padStart(32, "0"), packetId: index.padStart(64, "0"),
              deliveryPath: "direct_receipt", receiptVerified: true, outboxPending: false,
              deliveryStateDegraded: false, snapshotRefreshFailed: false,
            };
        native.committed.set(requestId, answer);
        return answer;
      }
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
}

export async function settle() {
  for (let round = 0; round < 40; round += 1) await Promise.resolve();
}

/** The intents the device keeps, decoded, in the order it keeps them. */
export function keptIntents() {
  return native.rows.map((row) => ({ requestId: row.requestId, intent: decodeSendIntent(row.intent) }));
}

export interface World {
  scoped: SendQueue<ScopedSendTarget>;
  direct: SendQueue<DirectSendTarget>;
  drafts: ReturnType<typeof createConversationDrafts>;
  sends: ReturnType<typeof createTextSends>;
}

let requestCounter = 0;

/** One app session: its own queues, drafts and send flow over the shared native side. */
export function session(options: { heldAtStart?: boolean } = {}): World {
  const drafts = createConversationDrafts();
  return {
    // A transient refusal is tried again at once here, not after the production waits.
    scoped: createSendQueue({
      ...scopedSendDependencies(sendScoped, vi.fn(), scopedSendDurability),
      wait: () => Promise.resolve(),
      heldAtStart: options.heldAtStart ?? false,
    }),
    direct: createSendQueue({
      ...directSendDependencies(sendDirect, vi.fn(), directSendDurability),
      heldAtStart: options.heldAtStart ?? false,
    }),
    drafts,
    sends: createTextSends(drafts, () => {
      requestCounter += 1;
      return requestCounter.toString(16).padStart(32, "a");
    }),
  };
}

/** A restart: a new session reloads what the device keeps, then sends it. */
export async function restart(): Promise<World> {
  const next = session({ heldAtStart: true });
  await hydrateDurableSends(ACCOUNT, { list: listPendingSends }, { direct: next.direct, scoped: next.scoped }, () => true, () => undefined);
  await settle();
  return next;
}

export const channelKey = (channelId: string) => `space:${SPACE}:${channelId}`;

/**
 * A channel composer: the conversation's draft, typing and picks the way `ScopedComposer` and
 * `useMentionSuggest` write them, and Enter through `scopedTextSendFlow`.
 */
export function channelComposer(world: World, channelId: string) {
  const key = channelKey(channelId);
  let replyTo: ComposerReply | null = null;
  let judge: ((text: string) => Promise<boolean>) | undefined;
  return {
    key,
    get text() { return world.drafts.read(key).text; },
    get free() { return freeDraft(world.drafts.read(key)); },
    get references() { return world.drafts.read(key).references; },
    /** The field became `next`; false when the draft refused it. */
    type(next: string) { return world.drafts.type(key, next); },
    /** Types "#" and the start of `name` at the caret (the end, or `at`), then picks the channel. */
    pick(name: string, id: string, at?: number) {
      const before = world.drafts.read(key).text;
      const caret = at ?? before.length;
      const typed = `${before.slice(0, caret)}#${name.slice(0, 2)}${before.slice(caret)}`;
      if (!world.drafts.type(key, typed)) return false;
      const token = findChannelToken(typed, caret + 3)!;
      const picked = pickedReplacement(typed, { ...token, kind: "channel" }, { channelId: id, name })!;
      return world.drafts.replace(key, picked.start, picked.end, picked.insert, { reference: picked.reference! });
    },
    /** Picks the channel for the "#" being typed at `caret`, as the list's pick does. */
    pickAt(caret: number, name: string, id: string) {
      const text = world.drafts.read(key).text;
      const token = findChannelToken(text, caret);
      if (token === null) return false;
      const picked = pickedReplacement(text, { ...token, kind: "channel" }, { channelId: id, name })!;
      return world.drafts.replace(key, picked.start, picked.end, picked.insert, { reference: picked.reference! });
    },
    reply(answered: ComposerReply | null) { replyTo = answered; },
    checkWith(check: ((text: string) => Promise<boolean>) | undefined) { judge = check; },
    enter() {
      return world.sends.send(scopedTextSendFlow({
        key, spaceId: SPACE, channelId, replyTo,
        ...(judge === undefined ? {} : { judge: (text: string) => judge!(text) }),
        queue: world.scoped,
      }));
    },
  };
}

/** A conversation composer, the way `MessageComposer` writes its draft and sends through `directTextSendFlow`. */
export function conversationComposer(world: World, peerAccountId: string) {
  const key = `dm:${ACCOUNT}:${peerAccountId}`;
  let replyTo: ComposerReply | null = null;
  return {
    key,
    get text() { return world.drafts.read(key).text; },
    type(next: string) { return world.drafts.type(key, next); },
    reply(answered: ComposerReply | null) { replyTo = answered; },
    enter() {
      return world.sends.send(directTextSendFlow({ key, accountId: ACCOUNT, peerAccountId, replyTo, queue: world.direct }));
    },
  };
}
