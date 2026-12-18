// Per-friend direct messages for the preview. The shared mock
// (`installTauriMock`) keeps one conversation for every peer, which is what
// its harnesses need; the preview gives each friend a history of its own, so
// it answers the conversation commands itself before the mock sees them.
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

import { createDmFileCommands, dmFileView } from "./dm-files-backend.mjs";
import { LOCAL_DEVICE_ID } from "./fixtures/people.mjs";
import { accountId, hexId, minutesAgo } from "./ids.mjs";
import { previewPng } from "./preview-files.mjs";

const PAGE_SIZE = 20;
/** Wall-clock delay before a sent packet's own activity entry steps from "pending" to "received" (scoped-voice.mjs's own LINK_SETUP_MS is the same order of magnitude). */
const DELIVERY_STEP_MS = 900;
/** Friends `send_direct_message` cannot reach right now (Mert is away, Sofia does not want to be disturbed): their DM waits in the outbox, retrying. */
const UNREACHABLE_FRIENDS = new Set([accountId("mert"), accountId("sofia")]);

/** The one deliveryId/packetId scheme every view of a peer's message uses, so a sent message's own response and its later appearance in history always agree. */
function deliveryIdFor(peerAccountId, seq) {
  // 32 hex characters, as a delivery id is on the wire (the DM file commands check the shape).
  return hexId(`delivery:${peerAccountId}:${seq}`).slice(0, 32);
}

function packetIdFor(peerAccountId, seq) {
  return hexId(`packet:${peerAccountId}:${seq}`);
}

export function createDirectMessageBackend(world, host, mock) {
  let historySync = null;
  const conversations = new Map(
    Object.entries(structuredClone(world.directMessages)).map(([peerAccountId, history]) => [
      peerAccountId,
      {
        readThroughSeq: history.readThrough,
        messages: history.messages.map(([direction, minutes, text, files, replyTo, expression], index) => ({
          direction: direction === "out" ? "outgoing" : "incoming",
          createdAtMs: minutesAgo(minutes),
          // P-MULTI-DEVICE-DM, D4: a DM the world says its author edited, a minute after writing it.
          editedAtMs: world.dmEdited?.[peerAccountId]?.includes(index) ? minutesAgo(minutes - 1) : null,
          text,
          seq: index + 1,
          reactions: structuredClone(world.dmReactions?.[peerAccountId]?.[index] ?? []),
          // The files the DM carries (test round 1, T29h): records `dm-files-backend.mjs` reads and changes.
          files: files ?? [],
          // #182 preview: the first message of a conversation is a friend's shared copy, so
          // the message info line has a state to show (it adds no timeline marker). A scenario
          // may also name own DMs restored from the friend's copy (`dm-restored`).
          friendCopy: index === 0 || world.dmRestored?.[peerAccountId]?.includes(index) === true,
          // The DM this one answers (test round 1, T20): the index of an earlier one, or "missing".
          replyTo: replyTo ?? null,
          // A GIF or sticker the DM carries (test round 1, GIFs): `{ gif }` or `{ sticker }`.
          gif: expression?.gif ?? null,
          sticker: expression?.sticker ?? null,
          // Forwarding: a DM the world marks forwarded wears the label.
          forwarded: expression?.forwarded === true,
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

  /** The reader's own DM `deliveryId` of the conversation, else the backend's refusal. */
  function ownMessage(peerAccountId, deliveryId) {
    const message = conversation(peerAccountId).messages.find(
      (candidate) => deliveryIdFor(peerAccountId, candidate.seq) === deliveryId,
    );
    if (message === undefined || message.direction !== "outgoing") {
      throw { code: "direct_message_change_unavailable" };
    }
    return message;
  }

  /** The delivery an edit or delete of `deliveryId` goes out as: handed to the peer at once. */
  function changeResponse(peerAccountId, deliveryId) {
    changes += 1;
    return {
      revision: host.revision(),
      snapshot: null,
      accountId: host.accountId(),
      peerAccountId,
      deliveryId: hexId(`change:${deliveryId}:${changes}`).slice(0, 32),
      packetId: hexId(`change-packet:${deliveryId}:${changes}`),
      deliveryPath: "direct_receipt",
      receiptVerified: false,
      outboxPending: false,
      deliveryStateDegraded: false,
      snapshotRefreshFailed: false,
    };
  }
  let changes = 0;

  /** What a send that answers the DM `deliveryId` names stores: its index in the archive, or "missing" (test round 1, T20). */
  function replyIndex(peerAccountId, deliveryId) {
    if (deliveryId === null || deliveryId === undefined) return null;
    const index = conversation(peerAccountId).messages.findIndex(
      (message) => deliveryIdFor(peerAccountId, message.seq) === deliveryId,
    );
    return index < 0 ? "missing" : index;
  }

  /** The quote of the DM `message` answers, resolved from the archive as it is now (T20). */
  function replyView(peerAccountId, message) {
    if (message.replyTo === null) return null;
    if (message.replyTo === "missing") {
      return {
        deliveryId: hexId(`delivery:missing:${peerAccountId}:${message.seq}`).slice(0, 32),
        state: "missing",
        authorAccountId: null,
        excerpt: null,
        mentionsReader: false,
        expression: null,
      };
    }
    const target = conversation(peerAccountId).messages[message.replyTo];
    return {
      deliveryId: deliveryIdFor(peerAccountId, target.seq),
      state: "available",
      authorAccountId: target.direction === "outgoing" ? host.accountId() : peerAccountId,
      excerpt: [...target.text.split("\n")[0]].slice(0, 120).join(""),
      mentionsReader: target.direction === "outgoing" && message.direction === "incoming",
      // A quoted GIF or sticker shows as its kind, never as its text.
      expression: target.gif !== null ? "gif" : target.sticker !== null ? "sticker" : null,
    };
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
      pageCursor: String(message.seq),
      text: message.text,
      editedAtMs: message.editedAtMs ?? null,
      unreadable: false,
      // #182: only true is sent, as the host does.
      ...(message.friendCopy === true ? { friendCopy: true } : {}),
      replyTo: replyView(peerAccountId, message),
      attachments: (message.files ?? []).map((file, index) => dmFileView(peerAccountId, message.seq, index, file)),
      reactions: structuredClone(message.reactions ?? []),
      gif: structuredClone(message.gif ?? null),
      // Sent only when the DM carries one, as the host does.
      ...(message.sticker === null || message.sticker === undefined
        ? {}
        : { sticker: structuredClone(message.sticker) }),
      ...(message.forwarded === true ? { forwarded: true } : {}),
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

  /**
   * Sends `text` to `peerAccountId`: the message lands in the conversation and, while the network
   * is up (`tracked`), an outbox entry follows it -- "pending", stepped to "received" when the peer
   * is `reachable`, else "retrying" for good. `send_packet` tracks a send only while reachable.
   */
  function sendText(peerAccountId, text, reachable, tracked = reachable, replyTo = null) {
    const target = conversation(peerAccountId);
    const seq = (target.messages.at(-1)?.seq ?? 0) + 1;
    const createdAtMs = Date.now();
    target.messages.push({ direction: "outgoing", createdAtMs, text, seq, replyTo: replyIndex(peerAccountId, replyTo) });
    target.readThroughSeq = seq;
    const deliveryId = deliveryIdFor(peerAccountId, seq);
    const packetId = packetIdFor(peerAccountId, seq);
    if (tracked) {
      // Pending now, stepped to received below: `receiptVerified` stays false in the response
      // either way (see the return below), so the projection reads this device's own
      // retry-eligible "pending" entry until the step below flips it, exactly the two-phase tick a
      // real send shows rather than an instant, unearned "verified".
      const entry = {
        deliveryId,
        packetId,
        localDeviceId: LOCAL_DEVICE_ID,
        localDeviceGeneration: 1,
        direction: "outgoing",
        peerAccountId,
        deliveryRevision: 1,
        packetKind: "generic",
        contentType: "text/plain; charset=utf-8",
        byteCount: new TextEncoder().encode(text).length,
        createdAtMs,
        state: reachable ? "pending" : "retrying",
        localDelivery: {
          attemptCount: 1,
          lastAttemptAtMs: createdAtMs,
          nextRetryAtMs: reachable ? null : createdAtMs + 60_000,
          terminalAtMs: null,
          mailboxStored: false,
        },
        issue: { reason: "none", source: "unknown", retryAvailable: false, cancelAvailable: false,
          needsUserAction: false, recovery: "none" },
      };
      activity = [entry, ...activity];
      publishActivity();
      if (reachable) {
        host.schedule?.(() => {
          entry.state = "received";
          entry.localDelivery = { ...entry.localDelivery, terminalAtMs: Date.now() };
          publishActivity();
        }, DELIVERY_STEP_MS);
      }
    }
    return {
      revision: host.revision(),
      snapshot: null,
      accountId: host.accountId(),
      peerAccountId,
      deliveryId,
      packetId,
      deliveryPath: reachable ? "direct_receipt" : "deferred",
      receiptVerified: false,
      outboxPending: !reachable,
      deliveryStateDegraded: false,
      snapshotRefreshFailed: false,
    };
  }

  const commands = {
    /** A DM sticker's bytes: the preview's own placeholder image, never a real file. */
    dm_sticker_bytes() {
      return Array.from(previewPng("sticker.png", 96, 96));
    },
    // #142: the conversation's shared pinned list; the preview pins what `world.dmPinned` names.
    pinned_direct_messages(args) {
      const pinned = world.dmPinned?.[args.peerAccountId] ?? [];
      const { messages } = conversation(args.peerAccountId);
      return {
        messages: pinned
          .map((index) => messages[index])
          .filter((message) => message !== undefined)
          .reverse()
          .map((message) => ({ ...messageView(args.peerAccountId, message), pinned: true })),
        nextCursor: null,
      };
    },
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
        locked: false,
        messages: page.map((message) => messageView(args.peerAccountId, message)),
        nextBeforeSeq:
          oldest !== undefined && older.length > PAGE_SIZE ? String(oldest.seq) : null,
        readThroughSeq: readThroughSeq > 0 ? String(readThroughSeq) : null,
        readThroughCreatedAtMs: null,
      };
    },
    // The page that holds one DM (test round 1, T20 and T23): a window of messages around it, newest
    // first, with the cursor to page older ones and whether newer ones remain.
    // The DM list's rows in one call; the real backend cuts each page to what a row shows.
    get_dm_summary_pages(args) {
      return args.peerAccountIds.map((peerAccountId) => {
        try {
          return { peerAccountId, page: commands.get_conversation_page({ peerAccountId, beforeSeq: null }), errorCode: null };
        } catch (error) {
          return { peerAccountId, page: null, errorCode: error?.code ?? "message_history_failed" };
        }
      });
    },
    get_conversation_page_around(args) {
      const { messages, readThroughSeq } = conversation(args.peerAccountId);
      const index = messages.findIndex((message) => deliveryIdFor(args.peerAccountId, message.seq) === args.deliveryId);
      if (index < 0) throw { code: "message_history_failed" };
      const end = Math.min(messages.length, index + PAGE_SIZE / 2);
      const start = Math.max(0, end - PAGE_SIZE);
      const page = messages.slice(start, end).reverse();
      return {
        revision: host.revision(),
        locked: false,
        messages: page.map((message) => messageView(args.peerAccountId, message)),
        nextBeforeSeq: start > 0 ? String(page.at(-1).seq) : null,
        readThroughSeq: readThroughSeq > 0 ? String(readThroughSeq) : null,
        readThroughCreatedAtMs: null,
        hasNewer: end < messages.length,
      };
    },
    // The DMs a newer Yappers wrote that this build parked (P-FORWARD-COMPAT), oldest first.
    get_conversation_placeholders(args) {
      const parked = world.dmPlaceholders?.[args.peerAccountId] ?? [];
      return parked.map(([minutes, contentType], index) => ({
        deliveryId: hexId(`parked:${args.peerAccountId}:${index}`).slice(0, 32),
        packetId: hexId(`parked-packet:${args.peerAccountId}:${index}`),
        contentType,
        createdAtMs: minutesAgo(minutes),
      }));
    },
    // P-MULTI-DEVICE-DM, D4: an own DM edited or deleted for everyone; anything else is refused
    // as the backend refuses it.
    edit_direct_message(args) {
      const message = ownMessage(args.peerAccountId, args.deliveryId);
      if (args.text.trim().length === 0) throw { code: "direct_message_edit_empty" };
      message.text = args.text;
      message.editedAtMs = Date.now();
      return changeResponse(args.peerAccountId, args.deliveryId);
    },
    react_to_direct_message(args) {
      const message = conversation(args.peerAccountId).messages.find(
        (candidate) => deliveryIdFor(args.peerAccountId, candidate.seq) === args.deliveryId,
      );
      if (message === undefined) throw { code: "direct_message_reaction_unavailable" };
      if (typeof args.emoji !== "string" || args.emoji.length === 0 ||
          new TextEncoder().encode(args.emoji).length > 64 ||
          /[\p{White_Space}\p{Cc}]/u.test(args.emoji) ||
          [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(args.emoji)].length !== 1) {
        throw { code: "message_history_failed" };
      }
      const reactions = message.reactions ?? [];
      const existing = reactions.find((reaction) => reaction.emoji === args.emoji);
      if (args.present && !existing?.reactedByMe &&
          reactions.filter((reaction) => reaction.reactedByMe).length >= 20) {
        throw { code: "direct_message_reaction_at_capacity" };
      }
      const count = (existing?.count ?? 0) + (args.present ? (existing?.reactedByMe ? 0 : 1) : (existing?.reactedByMe ? -1 : 0));
      message.reactions = reactions.filter((reaction) => reaction.emoji !== args.emoji);
      if (count > 0) message.reactions.push({ emoji: args.emoji, count, reactedByMe: Boolean(args.present) });
      const reachable = !world.offline && !UNREACHABLE_FRIENDS.has(args.peerAccountId);
      return {
        ...changeResponse(args.peerAccountId, args.deliveryId),
        deliveryPath: reachable ? "direct_receipt" : "deferred",
        outboxPending: !reachable,
      };
    },
    delete_direct_message(args) {
      const message = ownMessage(args.peerAccountId, args.deliveryId);
      const target = conversation(args.peerAccountId);
      target.messages = target.messages.filter((candidate) => candidate !== message);
      return changeResponse(args.peerAccountId, args.deliveryId);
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
      const text = new TextDecoder().decode(Uint8Array.from(args.payload));
      return sendText(args.peerAccountId, text, !world.offline);
    },
    // `send_direct_message` (T20): the same DM, given as text; a friend it cannot reach keeps it
    // in the outbox, "retrying", which is how a queued DM reads in `get_recent_activity`.
    send_direct_message(args) {
      const reachable = !world.offline && !UNREACHABLE_FRIENDS.has(args.peerAccountId);
      return sendText(args.peerAccountId, args.text, reachable, !world.offline, args.replyTo);
    },
    // Live DM typing: this device's own signal goes nowhere here (the preview has no second
    // account to show it to). Preview only (a scenario's steps, the console): a friend starts or
    // stops typing, and the app is told with the event, as the backend does.
    send_dm_typing() {
      return { accountId: host.accountId(), sessionId: "1", networkGeneration: "1", outcome: "written" };
    },
    preview_set_dm_typing(args) {
      host.emit("dm-typing-changed", {
        accountId: host.accountId(),
        sessionId: "1",
        networkGeneration: "1",
        typingGeneration: "1",
        peerAccountId: args.peerAccountId,
        active: args.active === true,
        reset: false,
      });
      return null;
    },
    // The history this device pulls from the account's other devices: none to pull until a
    // scenario's steps or the console set one (`preview_set_dm_history_sync`).
    get_dm_history_sync_status() {
      return structuredClone(
        historySync ?? { accountId: host.accountId(), sessionId: 1, running: true, peers: [], routeError: null },
      );
    },
    preview_set_dm_history_sync(args) {
      historySync = {
        accountId: host.accountId(),
        sessionId: 1,
        running: true,
        peers: (args.peers ?? []).map((peer, index) => ({
          deviceId: hexId(`dm-history-device:${index}`),
          deviceGeneration: 1,
          cursor: String(peer.cursor),
          head: String(peer.head),
          syncing: peer.syncing === true,
          error: peer.error ?? null,
        })),
        routeError: null,
      };
      host.emit("dm-history-sync-changed", structuredClone(historySync));
      return null;
    },
    // Files in DMs and the conversation's shared content (test round 1, T29h and T23).
    ...createDmFileCommands({
      world,
      host,
      conversation,
      sendText,
      deliveryIdFor,
      unreachable: (peerAccountId) => UNREACHABLE_FRIENDS.has(peerAccountId),
    }),
  };

  return {
    receiveTimelineMessage(peerAccountId, text) {
      const { messages } = conversation(peerAccountId);
      messages.push({
        direction: "incoming", createdAtMs: Date.now(), text, seq: (messages.at(-1)?.seq ?? 0) + 1, replyTo: null,
      });
      publishActivity();
    },
    redirectTimelineReply(peerAccountId, seq, replyTo) {
      const { messages } = conversation(peerAccountId);
      const message = messages[seq - 1];
      message.replyTo = replyTo;
      publishActivity();
      return deliveryIdFor(peerAccountId, messages[replyTo].seq);
    },
    handles(command) {
      return Object.hasOwn(commands, command);
    },
    async invoke(command, args) {
      return structuredClone(await commands[command](args ?? {}));
    },
  };
}
