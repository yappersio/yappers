// The direct-message timeline's adapter (design-system 6.46, 10.9): turns a
// conversation's history (newest first, as the conversation store holds it)
// into the groups `HubTimeline` renders, with the same rules as Spaces --
// one author, five minutes, one calendar day -- and the "New messages"
// divider pinned to the first message that was unread when the view opened.
// Pure; `MessageTimeline` applies it.

import type {
  MessageDeliverySnapshot,
  ConversationMessageSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import {
  tickOffersRetry,
  type DeliveryTickState,
} from "../../shared/ui/composite/deliveryTickModel";
import {
  groupMessages,
  localDayKey,
} from "../../shared/ui/composite/messageGrouping";
import { projectMessageDelivery } from "./deliveryProjector";
import { projectedDirectTick, type DirectDeliveryLabel } from "./directDeliveryState";
import {
  chronologicalMessages,
  compareDecimalStrings,
} from "./messagesModel";

export interface DirectMessageGroup {
  /** The first message's key. */
  key: string;
  /** The reader's own messages. */
  own: boolean;
  startedAtMs: number;
  messages: ConversationMessageSnapshot[];
}

/** A message's stable key: its delivery id, which never changes once the message exists. */
export function directMessageKey(message: ConversationMessageSnapshot): string {
  return message.deliveryId;
}

/**
 * The oldest incoming message the reader had not read, or null. Taken once
 * when a conversation opens, so the divider stays put for the visit while
 * the view marks messages read.
 */
export function firstUnreadKey(
  newestFirst: readonly ConversationMessageSnapshot[],
  readThroughSeq: string | null,
  readThroughCreatedAtMs: number | null = null,
): string | null {
  let oldest: ConversationMessageSnapshot | null = null;
  for (const message of newestFirst) {
    if (message.direction !== "incoming") continue;
    if (readThroughCreatedAtMs !== null && message.createdAtMs <= readThroughCreatedAtMs) continue;
    if (
      readThroughSeq !== null &&
      compareDecimalStrings(message.archiveSeq, readThroughSeq) <= 0
    ) {
      continue;
    }
    if (
      oldest === null ||
      compareDecimalStrings(message.archiveSeq, oldest.archiveSeq) < 0
    ) {
      oldest = message;
    }
  }
  return oldest === null ? null : directMessageKey(oldest);
}

/**
 * Groups a conversation (newest first) oldest first. The first unread
 * message always opens a group, so the divider sits between two groups.
 */
export function groupDirectMessages(
  newestFirst: readonly ConversationMessageSnapshot[],
  unreadKey: string | null,
  dayOf: (timeMs: number) => string = localDayKey,
): DirectMessageGroup[] {
  return groupMessages(chronologicalMessages(newestFirst), {
    keyOf: directMessageKey,
    authorOf: (message) => message.direction,
    timeOf: (message) => message.createdAtMs,
    dayOf,
    breakBefore: (message) =>
      unreadKey !== null && directMessageKey(message) === unreadKey,
  }).map((group) => ({
    key: group.key,
    own: group.author === "outgoing",
    startedAtMs: group.startedAtMs,
    messages: group.messages,
  }));
}

/** The files of two reads of one message stand alike: same files, each in the same state. */
function sameFiles(
  left: ConversationMessageSnapshot["attachments"],
  right: ConversationMessageSnapshot["attachments"],
): boolean {
  return (
    left === right ||
    (left.length === right.length &&
      left.every((file, index) => {
        const other = right[index];
        return (
          other !== undefined &&
          file.contentId === other.contentId &&
          file.fileName === other.fileName &&
          file.mediaType === other.mediaType &&
          file.plaintextBytes === other.plaintextBytes &&
          file.fetchCancelId === other.fetchCancelId &&
          file.state === other.state &&
          file.wait?.receivedBytes === other.wait?.receivedBytes &&
          file.wait?.retrying === other.wait?.retrying &&
          file.failure === other.failure
        );
      }))
  );
}

function sameReactions(
  left: readonly { emoji: string; count: number; reactedByMe: boolean }[],
  right: readonly { emoji: string; count: number; reactedByMe: boolean }[],
): boolean {
  return left === right || (left.length === right.length && left.every((chip, index) => {
    const other = right[index];
    return other !== undefined && chip.emoji === other.emoji && chip.count === other.count && chip.reactedByMe === other.reactedByMe;
  }));
}

function sameMessage(
  left: ConversationMessageSnapshot,
  right: ConversationMessageSnapshot,
): boolean {
  return (
    left === right ||
    (left.deliveryId === right.deliveryId &&
      left.archiveSeq === right.archiveSeq &&
      left.text === right.text &&
      left.createdAtMs === right.createdAtMs &&
      (left.editedAtMs ?? null) === (right.editedAtMs ?? null) &&
      left.replyTo?.deliveryId === right.replyTo?.deliveryId &&
      left.replyTo?.state === right.replyTo?.state &&
      left.replyTo?.authorAccountId === right.replyTo?.authorAccountId &&
      left.replyTo?.excerpt === right.replyTo?.excerpt &&
      left.replyTo?.mentionsReader === right.replyTo?.mentionsReader &&
      sameReactions(left.reactions ?? [], right.reactions ?? []) &&
      sameFiles(left.attachments, right.attachments) &&
      (left.videoPosters?.length ?? 0) === (right.videoPosters?.length ?? 0) &&
      (left.videoPosters ?? []).every(({ video, poster }, i) =>
        video === right.videoPosters?.[i]?.video && poster === right.videoPosters[i]?.poster))
  );
}

/**
 * Keeps the previous object of every group whose messages did not change,
 * so the timeline's memoised items skip it when a page lands or a refresh
 * rebuilds the history.
 */
export function stabilizeGroups(
  previous: readonly DirectMessageGroup[],
  next: DirectMessageGroup[],
): DirectMessageGroup[] {
  if (previous.length === 0) return next;
  const byKey = new Map(previous.map((group) => [group.key, group]));
  return next.map((group) => {
    const before = byKey.get(group.key);
    if (
      before === undefined ||
      before.own !== group.own ||
      before.messages.length !== group.messages.length ||
      !before.messages.every((message, index) => sameMessage(message, group.messages[index]))
    ) {
      return group;
    }
    return before;
  });
}

/** The group a message key belongs to, or null. */
export function groupKeyOf(
  groups: readonly DirectMessageGroup[],
  messageKey: string | null,
): string | null {
  if (messageKey === null) return null;
  for (const group of groups) {
    if (group.messages.some((message) => directMessageKey(message) === messageKey)) {
      return group.key;
    }
  }
  return null;
}

/** The day divider's date format: weekday, day and month. */
export function dayDividerFormat(localeTag: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(localeTag, {
    weekday: "long",
    day: "numeric",
    month: "long",
  });
}

/** What the day divider says: today, yesterday, or the weekday and date. */
export function dayDividerLabel(
  timeMs: number,
  nowMs: number,
  format: Intl.DateTimeFormat,
  copy: { today: string; yesterday: string },
): string {
  const day = localDayKey(timeMs);
  if (day === localDayKey(nowMs)) return copy.today;
  const yesterday = new Date(nowMs);
  yesterday.setDate(yesterday.getDate() - 1);
  if (day === localDayKey(yesterday.getTime())) return copy.yesterday;
  return format.format(timeMs);
}

/** A message time as the concept mockups show it, the same as in Spaces: 24-hour "18:02" in every locale. */
export function messageTimeFormat(localeTag: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(localeTag, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
}

/** One own message's delivery, as the row shows it: the tick, its label and the actions it offers. */
export interface DirectDeliveryView {
  tick: DeliveryTickState;
  /** The state the tick names (DM-7). */
  label: DirectDeliveryLabel;
  /** Retry and Cancel are offered (the projection's own eligibility). */
  actionable: boolean;
  /**
   * The message was not delivered and left the queue (never-brick R4: given up after 30 days,
   * or its friendship ended): "Send again" sends its text as a new message.
   */
  resendable: boolean;
}

/** The outgoing Activity entries of a conversation, by delivery id and by packet id, indexed once. */
export type ActivityIndex = ReadonlyMap<string, MessageDeliverySnapshot>;

export function indexActivity(items: readonly MessageDeliverySnapshot[]): ActivityIndex {
  const index = new Map<string, MessageDeliverySnapshot>();
  for (const item of items) {
    if (item.direction !== "outgoing" || item.packetKind !== "generic") continue;
    index.set(`d:${item.peerAccountId}:${item.deliveryId}`, item);
    index.set(`p:${item.peerAccountId}:${item.packetId}`, item);
  }
  return index;
}

/**
 * The tick of an own message from the delivery projection (design-system
 * 6.48): "delivered" only with a verified receipt, "sent" when the packet
 * left this device without one, never "read". Another person's message,
 * and an own message the projection knows nothing about, show no tick.
 */
export function directDeliveryView(
  message: ConversationMessageSnapshot,
  response: PacketDeliveryResponse | undefined,
  activity: ActivityIndex,
): DirectDeliveryView | null {
  if (message.direction !== "outgoing") return null;
  const match =
    activity.get(`d:${message.peerAccountId}:${message.deliveryId}`) ??
    activity.get(`p:${message.peerAccountId}:${message.packetId}`);
  const projection = projectMessageDelivery(message, response, match === undefined ? [] : [match]);
  const tick = projectedDirectTick(projection.kind);
  if (tick === null) return null;
  return {
    tick: tick.state,
    label: tick.label,
    actionable: projection.kind !== "sent" && tickOffersRetry(tick.state, projection.retryEligible),
    resendable: projection.kind === "failed",
  };
}

/** Every own message's delivery view, by delivery id (one pass over the history). */
export function directDeliveryViews(
  newestFirst: readonly ConversationMessageSnapshot[],
  responses: Readonly<Record<string, PacketDeliveryResponse>>,
  activity: ActivityIndex,
): ReadonlyMap<string, DirectDeliveryView> {
  const views = new Map<string, DirectDeliveryView>();
  for (const message of newestFirst) {
    const view = directDeliveryView(message, responses[message.deliveryId], activity);
    if (view !== null) views.set(message.deliveryId, view);
  }
  return views;
}
