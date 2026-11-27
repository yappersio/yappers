import {
  acknowledgeInbox,
  addInboxEvent,
  inboxStore,
  inboxSession,
  upgradeInboxBackfill,
} from "./inboxStore";
import { inboxPreferencesStore } from "./inboxPreferences";
import { inboxDefinition, inboxKindEnabled } from "./inboxRegistry";
import {
  notificationPreferencesStore,
  isChannelMuted,
  isSpaceMuted,
} from "./notificationPreferences";
import { metadataInboxEvent, type InboxEvent, type InboxItem } from "./inboxModel";
import type { Delivery } from "./notificationDecision";
import type { Notice } from "./notificationText";
import { logSuppressed } from "./notificationGateLog";
import { lockedChatKeys } from "../../features/chatLock/chatLockStore";
import { sourceIsLocked } from "../../features/chatLock/chatLockPurge";
import { chatLockStore } from "../../features/chatLock/chatLockStore";
export type InboxDeliverySink = (
  event: InboxItem,
  delivery: Delivery | null | undefined,
  notice?: Notice,
) => void;
let sink: InboxDeliverySink | null = null;
let session = -1;
const deliveredWithoutStorage = new Set<string>();
const quietBackfills = new Set<string>();
function remember(set: Set<string>, id: string) {
  set.add(id);
  if (set.size > 500) set.delete(set.values().next().value!);
}
const pending = new Map<
  string,
  {
    timer: ReturnType<typeof setTimeout>;
    item: InboxItem;
    delivery: Delivery | null | undefined;
    notice?: Notice;
  }
>();
function clearPending() {
  for (const entry of pending.values()) clearTimeout(entry.timer);
  pending.clear();
}
export function installInboxDelivery(next: InboxDeliverySink): () => void {
  clearPending();
  sink = next;
  return () => {
    if (sink === next) {
      sink = null;
      clearPending();
    }
  };
}
/** All event producers pass through this gate before either inbox or OS delivery. */
export function publishInboxEvent(
  accountId: string,
  event: InboxEvent,
  delivery?: Delivery | null,
  notice?: Notice,
): void {
  if (inboxStore.getState().accountId !== accountId) return;
  const own = inboxSession();
  if (session !== own) {
    session = own;
    deliveredWithoutStorage.clear();
    quietBackfills.clear();
  }
  const enabled = inboxKindEnabled(event.kind, inboxPreferencesStore.getState().preferences);
  if (!enabled && inboxDefinition(event.kind).category !== "friends")
    return logSuppressed(event.kind, "kind_disabled");
  const prefs = notificationPreferencesStore.getState().preferences;
  const source = event.source;
  // #173: a locked chat's row never enters the bell while the Locked view is closed; its
  // content-free OS notice is delivered by the engine instead.
  if (chatLockStore.getState().status?.sessionOpen !== true && sourceIsLocked(source, lockedChatKeys()))
    return logSuppressed(event.kind, "chat_locked");
  if (
    (source.type === "channel" || source.type === "thread" || source.type === "invite" || source.type === "report") &&
    source.space &&
    isSpaceMuted(prefs, source.space)
  )
    return logSuppressed(event.kind, "space_muted");
  if ((source.type === "channel" || source.type === "thread") && isChannelMuted(prefs, source.space, source.channel))
    return logSuppressed(event.kind, "channel_muted");
  // DND suppresses attention, not security history or actionable source recovery.
  const quiet =
    delivery === null ||
    prefs.doNotDisturb ||
    inboxDefinition(event.kind).os === "quiet" ||
    (delivery?.toast === false && delivery.sound === null);
  const deliverWithoutStorage = () => {
    if (!enabled) return logSuppressed(event.kind, "kind_disabled");
    if (quiet) return logSuppressed(event.kind, prefs.doNotDisturb ? "do_not_disturb" : "quiet");
    if (!sink) return logSuppressed(event.kind, "not_current");
    if (deliveredWithoutStorage.has(event.id)) return logSuppressed(event.kind, "duplicate");
    remember(deliveredWithoutStorage, event.id);
    sink?.(
      {
        ...metadataInboxEvent(event),
        at: Date.now(),
        acknowledgedAt: null,
        outcome: null,
        count: 1,
        receipts: [event.id],
      },
      delivery,
      notice,
    );
  };
  // Ordinary unread messages belong in their conversation list, never in the bell.
  if (event.kind === "directMessage" || event.kind === "channelMessage") {
    if (delivery) deliverWithoutStorage();
    else logSuppressed(event.kind, delivery === null ? "decision_null" : "no_toast");
    return;
  }
  void addInboxEvent(accountId, event).then((fresh) => {
    if (inboxStore.getState().accountId !== accountId || own !== inboxSession()) return;
    if (!enabled && fresh) acknowledgeInbox(event.id);
    if (inboxStore.getState().readFailed) {
      deliverWithoutStorage();
      return;
    }
    let item = inboxStore
      .getState()
      .document.items.find((item) => item.id === event.id || item.receipts.includes(event.id));
    if (!item || item.outcome || item.acknowledgedAt !== null) return;
    if (fresh && event.backfilled && quiet && item.id === event.id) {
      const current = new Set(inboxStore.getState().document.items.map((row) => row.id));
      for (const id of quietBackfills) if (!current.has(id)) quietBackfills.delete(id);
      quietBackfills.add(item.id);
    }
    if (!enabled) return logSuppressed(event.kind, "kind_disabled");
    if (quiet) return logSuppressed(event.kind, prefs.doNotDisturb ? "do_not_disturb" : "quiet");
    const upgrade = quietBackfills.delete(item.id);
    if (!fresh && !upgrade) return logSuppressed(event.kind, "duplicate");
    if (upgrade) {
      upgradeInboxBackfill(item.id, event);
      item = inboxStore.getState().document.items.find((row) => row.id === item!.id)!;
    }
    // Test 0.0.1 #62: a friend request tells at once, as a direct message does: nothing
    // coalesces with it, and no timer stands between it and the system notification.
    if (event.kind === "friendRequest" || event.kind === "friendAccepted") {
      sink?.(item, delivery, notice);
      return;
    }
    const key = `${accountId}:${item.id}`;
    const previous = pending.get(key);
    if (previous) {
      previous.item = item;
      previous.delivery = delivery;
      previous.notice = notice;
      return;
    }
    if (pending.size >= 500) {
      const oldest = pending.keys().next().value!;
      clearTimeout(pending.get(oldest)!.timer);
      pending.delete(oldest);
    }
    const entry = {
      item,
      delivery,
      notice,
      timer: setTimeout(() => {
        pending.delete(key);
        if (
          inboxStore.getState().accountId !== accountId ||
          inboxSession() !== own ||
          !inboxKindEnabled(event.kind, inboxPreferencesStore.getState().preferences) ||
          notificationPreferencesStore.getState().preferences.doNotDisturb
        )
          return;
        const current = inboxStore
          .getState()
          .document.items.find((item) => item.id === entry.item.id);
        if (current && !current.outcome && current.acknowledgedAt === null)
          sink?.(current, entry.delivery, entry.notice);
      }, 400),
    };
    pending.set(key, entry);
  });
}
