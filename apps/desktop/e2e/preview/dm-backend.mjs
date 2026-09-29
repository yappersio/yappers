// Per-friend direct messages for the preview. The shared mock
// (`installTauriMock`) keeps one conversation for every peer, which is what
// its harnesses need; the preview gives each friend a history of its own, so
// it answers the four conversation commands itself before the mock sees them.
//
// A sent message's delivery tick is not read back from
// `get_conversation_page`: `ConversationMessageSnapshot` (backend.ts) carries
// no delivery-state field at all, only `deliveryId`/`packetId`.
// `deliveryProjector.ts`'s `projectMessageDelivery` instead matches those
// same two ids against `get_recent_activity`'s own items, so this backend
// keeps its own activity entry per send, stepping it from "pending" to
// "received" through `mock.setActivity`/`mock.emitStateChanged` (the same
// control surface `product-shell-mock.mjs` returns from `installTauriMock`,
// threaded in from install-preview.mjs) -- the direct-message equivalent of
// how a scoped message's own delivery tick steps from "sent" to "delivered"
// (scoped-messages.mjs, through `context.later`). "sent" only means this
// device handed the packet off; "received" is the peer's own receipt, the
// actual evidence `projectMessageDelivery`'s "verified" tick claims (P6
// review P6-C-5) -- both step the same projected `kind` (`deliveryProjector.ts`
// treats "sent" and "received" alike), so this is a fixture honesty fix, not
// a visible behaviour change.

import { LOCAL_DEVICE_ID } from "./fixtures/people.mjs";
import { minutesAgo } from "./ids.mjs";

const PAGE_SIZE = 20;
/** Wall-clock delay before a sent packet's own activity entry steps from "pending" to "received" (scoped-voice.mjs's own LINK_SETUP_MS is the same order of magnitude). */
const DELIVERY_STEP_MS = 900;

/** The one deliveryId/packetId scheme every view of a peer's message uses, so a sent message's own response and its later appearance in history always agree. */
function deliveryIdFor(peerAccountId, seq) {
  return `preview-dm-${peerAccountId.slice(0, 8)}-${seq}`;
}

function packetIdFor(peerAccountId, seq) {
  return `preview-dm-packet-${peerAccountId.slice(0, 8)}-${seq}`;
}

export function createDirectMessageBackend(world, host, mock) {
  const conversations = new Map(
    Object.entries(structuredClone(world.directMessages)).map(([peerAccountId, history]) => [
      peerAccountId,
      {
        readThroughSeq: history.readThrough,
        messages: history.messages.map(([direction, minutes, text], index) => ({
          direction: direction === "out" ? "outgoing" : "incoming",
          createdAtMs: minutesAgo(minutes),
          text,
          seq: index + 1,
        })),
      },
    ]),
  );
  // This backend's own copy of the shared activity list, kept in step with
  // the mock's (world.activity seeds it once at startup; every later change
  // to a sent packet's own entry goes through `publishActivity`, the only
  // writer of DM-related entries into it).
  let activity = structuredClone(world.activity);

  function conversation(peerAccountId) {
    let found = conversations.get(peerAccountId);
    if (found === undefined) {
      found = { readThroughSeq: 0, messages: [] };
      conversations.set(peerAccountId, found);
    }
    return found;
  }

  function messageView(peerAccountId, message) {
    return {
      direction: message.direction,
      peerAccountId,
      deliveryId: deliveryIdFor(peerAccountId, message.seq),
      packetId: packetIdFor(peerAccountId, message.seq),
      createdAtMs: message.createdAtMs,
      admittedAtMs: message.createdAtMs + 400,
      archiveSeq: String(message.seq),
      text: message.text,
      replyTo: null,
    };
  }

  /**
   * Publishes the current `activity` array and bumps the shared snapshot's
   * revision, so `useDeliveryProjection`'s own revision-watching refetches
   * it. `mock` is only wired from `install-preview.mjs`'s real preview boot;
   * a caller with no use for delivery ticks (this file's own tests included)
   * can build this backend without one, and a send there still lands in
   * history correctly, just without a stepped tick.
   */
  function publishActivity() {
    if (mock === undefined) return;
    const revision = host.revision() + 1;
    mock.setActivity(activity, world.providerActivity, revision);
    mock.emitStateChanged(revision);
  }

  const commands = {
    get_conversation_page(args) {
      const { messages, readThroughSeq } = conversation(args.peerAccountId);
      const before =
        args.beforeSeq === null || args.beforeSeq === undefined
          ? Number.POSITIVE_INFINITY
          : Number(args.beforeSeq);
      const older = messages.filter((message) => message.seq < before);
      const page = older.slice(-PAGE_SIZE).reverse();
      const oldest = page.at(-1);
      return {
        revision: host.revision(),
        messages: page.map((message) => messageView(args.peerAccountId, message)),
        nextBeforeSeq:
          oldest !== undefined && older.length > PAGE_SIZE ? String(oldest.seq) : null,
        readThroughSeq: readThroughSeq > 0 ? String(readThroughSeq) : null,
      };
    },
    mark_conversation_read(args) {
      const target = conversation(args.peerAccountId);
      target.readThroughSeq = Math.max(target.readThroughSeq, Number(args.archiveSeq));
      return { revision: host.revision(), readThroughSeq: String(target.readThroughSeq) };
    },
    clear_conversation_history(args) {
      const target = conversation(args.peerAccountId);
      const removed = target.messages.length;
      target.messages = [];
      target.readThroughSeq = 0;
      return { revision: host.revision(), removed };
    },
    send_packet(args) {
      const target = conversation(args.peerAccountId);
      const text = new TextDecoder().decode(Uint8Array.from(args.payload));
      const seq = (target.messages.at(-1)?.seq ?? 0) + 1;
      const createdAtMs = Date.now();
      target.messages.push({ direction: "outgoing", createdAtMs, text, seq });
      target.readThroughSeq = seq;
      const deliveryId = deliveryIdFor(args.peerAccountId, seq);
      const packetId = packetIdFor(args.peerAccountId, seq);
      if (!world.offline) {
        // Pending now, stepped to received below: `receiptVerified` stays
        // false in the response either way (see the return below), so the
        // projection reads this device's own retry-eligible "pending" entry
        // until the step below flips it, exactly the two-phase tick a real
        // send shows rather than an instant, unearned "verified".
        const entry = {
          deliveryId,
          packetId,
          localDeviceId: LOCAL_DEVICE_ID,
          localDeviceGeneration: 1,
          direction: "outgoing",
          peerAccountId: args.peerAccountId,
          deliveryRevision: 1,
          packetKind: "generic",
          contentType: "text/plain; charset=utf-8",
          byteCount: new TextEncoder().encode(text).length,
          createdAtMs,
          state: "pending",
          localDelivery: {
            attemptCount: 1,
            lastAttemptAtMs: createdAtMs,
            nextRetryAtMs: null,
            terminalAtMs: null,
          },
        };
        activity = [entry, ...activity];
        publishActivity();
        host.schedule?.(() => {
          entry.state = "received";
          entry.localDelivery = { ...entry.localDelivery, terminalAtMs: Date.now() };
          publishActivity();
        }, DELIVERY_STEP_MS);
      }
      return {
        revision: host.revision(),
        snapshot: null,
        accountId: host.accountId(),
        peerAccountId: args.peerAccountId,
        deliveryId,
        packetId,
        deliveryPath: world.offline ? "deferred" : "direct_receipt",
        receiptVerified: false,
        outboxPending: world.offline,
        deliveryStateDegraded: false,
        snapshotRefreshFailed: false,
      };
    },
  };

  return {
    handles(command) {
      return Object.hasOwn(commands, command);
    },
    async invoke(command, args) {
      return structuredClone(commands[command](args ?? {}));
    },
  };
}
