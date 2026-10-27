import { acknowledgeInbox, addInboxEvent, inboxStore } from "./inboxStore";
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
export type InboxDeliverySink = (
  event: InboxItem,
  delivery: Delivery | null | undefined,
  notice?: Notice,
) => void;
let sink: InboxDeliverySink | null = null;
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
  const enabled = inboxKindEnabled(event.kind, inboxPreferencesStore.getState().preferences);
  if (!enabled && inboxDefinition(event.kind).category !== "friends") return;
  const prefs = notificationPreferencesStore.getState().preferences;
  const source = event.source;
  if (
    (source.type === "channel" || source.type === "invite") &&
    source.space &&
    isSpaceMuted(prefs, source.space)
  )
    return;
  if (source.type === "channel" && isChannelMuted(prefs, source.space, source.channel)) return;
  // DND suppresses attention, not security history or actionable source recovery.
  const quiet =
    prefs.doNotDisturb ||
    inboxDefinition(event.kind).os === "quiet" ||
    (delivery?.toast === false && delivery.sound === null);
  const deliverWithoutStorage = () => {
    if (!enabled || quiet) return;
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
    return;
  }
  void addInboxEvent(accountId, event).then((fresh) => {
    if (inboxStore.getState().accountId !== accountId) return;
    if (!enabled && fresh) acknowledgeInbox(event.id);
    if (inboxStore.getState().readFailed) {
      deliverWithoutStorage();
      return;
    }
    if (!fresh || !enabled || quiet) return;
    const item = inboxStore
      .getState()
      .document.items.find((item) => item.id === event.id || item.receipts.includes(event.id));
    if (!item || item.outcome) return;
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
