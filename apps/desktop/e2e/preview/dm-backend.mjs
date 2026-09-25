// Per-friend direct messages for the preview. The shared mock
// (`installTauriMock`) keeps one conversation for every peer, which is what
// its harnesses need; the preview gives each friend a history of its own, so
// it answers the four conversation commands itself before the mock sees them.

import { minutesAgo } from "./ids.mjs";

const PAGE_SIZE = 20;

export function createDirectMessageBackend(world, host) {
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
  let sent = 0;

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
      deliveryId: `preview-dm-${peerAccountId.slice(0, 8)}-${message.seq}`,
      packetId: `preview-dm-packet-${peerAccountId.slice(0, 8)}-${message.seq}`,
      createdAtMs: message.createdAtMs,
      admittedAtMs: message.createdAtMs + 400,
      archiveSeq: String(message.seq),
      text: message.text,
    };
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
      target.messages.push({ direction: "outgoing", createdAtMs: Date.now(), text, seq });
      target.readThroughSeq = seq;
      sent += 1;
      return {
        revision: host.revision(),
        snapshot: null,
        accountId: host.accountId(),
        peerAccountId: args.peerAccountId,
        deliveryId: `preview-dm-send-${sent}`,
        packetId: `preview-dm-send-packet-${sent}`,
        deliveryPath: world.offline ? "deferred" : "direct_receipt",
        receiptVerified: !world.offline,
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
