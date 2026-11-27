import type { ReportState } from "../../features/reporting/reportModel";
import { INBOX_KINDS, inboxDefinition, type InboxKind } from "./inboxRegistry";
export const INBOX_LIMIT = 500;
export const INBOX_RECEIPT_LIMIT = 20;
export const INBOX_CLOCK_SKEW_MS = 300_000;
export const INBOX_AGE_MS = 60 * 24 * 60 * 60 * 1000;
export type InboxOutcome =
  | "accepted"
  | "declined"
  | "handled"
  | "read"
  | "returned"
  | "joined"
  | "added"
  | "verified"
  | "gone"
  | "dismissed";
export type InboxSource =
  | { type: "report"; space: string; report: string }
  | { type: "friend"; peer: string; requestId: string }
  | { type: "join"; space: string; peer: string; requestedAt: number }
  | { type: "ownJoin"; space: string; requestedAt: number; verdict: "approved" | "declined" }
  | { type: "buddy"; peer: string }
  | { type: "channel"; space: string; channel: string; message: string; createdAt: number }
  /** A mention in a thread: it clears against that thread's own read position. */
  | {
      type: "thread";
      space: string;
      channel: string;
      thread: string;
      message: string;
      createdAt: number;
    }
  | { type: "direct"; peer: string; sequence: string; createdAt: number; delivery?: string }
  | {
      type: "invite";
      space: string | null;
      peer: string;
      sequence: string;
      createdAt: number;
      linkHash?: string;
      delivery?: string;
    }
  | { type: "call"; peer: string; callId: string; endedAt: number; video: boolean }
  | { type: "status"; key: string; route: string };
export interface InboxEvent {
  /** Transient catch-up provenance, removed before persistence. */
  backfilled?: true;
  id: string;
  kind: InboxKind;
  at: number;
  actor: string;
  context: string;
  source: InboxSource;
  /** Unknown data is retained only here, never granted UI authority. */
  ext: Record<string, unknown>;
}
export interface InboxItem extends InboxEvent {
  acknowledgedAt: number | null;
  /** Explicit local attention, independent of the source action outcome. */
  manuallyUnread?: true;
  outcome: InboxOutcome | null;
  count: number;
  /** Bounded source receipts prevent a coalesced burst being replayed after restart. */
  receipts: string[];
  /** Non-dominated direct read boundaries when arrival order and authored time differ. */
  readSources?: Extract<InboxSource, { type: "direct" }>[];
}
export interface InboxFacts {
  reportSpaces?: ReadonlySet<string>;
  reports?: Readonly<Record<string, Readonly<Record<string, ReportState>>>>;
  contacts?: Readonly<
    Record<string, { state: string; requestId: string | null; canAccept: boolean }>
  >;
  joins?: Readonly<Record<string, readonly string[]>>;
  ownJoins?: Readonly<Record<string, { requestedAt: number; status: string }>>;
  viewedSpace?: string | null;
  viewedSpaceList?: boolean;
  buddies?: Readonly<Record<string, { trusted: boolean; trustsBack: boolean }>>;
  channelCursors?: Readonly<Record<string, string | null>>;
  /** `space/thread` to the signed time of the newest message read there (null before any). */
  threadReads?: Readonly<Record<string, number | null>>;
  directRead?: Readonly<Record<string, { sequence: string | null; createdAt: number | null }>>;
  joinedSpaces?: ReadonlySet<string>;
  returnedCalls?: Readonly<Record<string, number>>;
  verifiedBackup?: boolean;
  resolvedStatuses?: ReadonlySet<string>;
  viewedStatuses?: ReadonlySet<string>;
}
export function channelMessageCursor(source: { createdAt: number; message: string }): string {
  return source.createdAt.toString(16).padStart(16, "0") + source.message;
}
const decimalAfter = (a: string, b: string) =>
  a.length > b.length || (a.length === b.length && a > b);
/** Undefined facts mean unknown/loading, never absence. */
export function resolveInboxItem(item: InboxItem, facts: InboxFacts): InboxOutcome | null {
  if (item.readSources?.length)
    return item.readSources.every(
      (source) => resolveInboxItem({ ...item, source, readSources: undefined }, facts) === "read",
    )
      ? "read"
      : null;
  const source = item.source;
  switch (source.type) {
    case "report": {
      if (facts.reportSpaces && !facts.reportSpaces.has(source.space)) return "gone";
      const reports = facts.reports?.[source.space];
      if (reports === undefined) return null;
      const state = reports[source.report];
      if (state === "resolved") return "handled";
      if (state === "dismissed") return "dismissed";
      return state === undefined ? "gone" : null;
    }
    case "friend": {
      if (!facts.contacts) return null;
      const contact = facts.contacts[source.peer];
      if (contact?.state === "accepted") return "accepted";
      if (contact?.state === "ignored" || contact?.state === "blocked") return "declined";
      return contact?.state === "pending" &&
        contact.canAccept &&
        contact.requestId === source.requestId
        ? null
        : "handled";
    }
    case "join":
      return facts.joins?.[source.space] === undefined
        ? null
        : facts.joins[source.space].includes(`${source.peer}:${source.requestedAt}`)
          ? null
          : "handled";
    case "ownJoin": {
      if (source.verdict === "approved")
        return facts.viewedSpace === source.space
          ? "read"
          : facts.joinedSpaces && !facts.joinedSpaces.has(source.space)
            ? "gone"
            : null;
      if (facts.viewedSpaceList) return "read";
      if (facts.ownJoins === undefined) return null;
      const pending = facts.ownJoins[source.space];
      return pending?.requestedAt === source.requestedAt && pending.status === "declined"
        ? null
        : "handled";
    }
    case "buddy":
      return facts.buddies === undefined
        ? null
        : facts.buddies[source.peer]?.trusted
          ? "added"
          : !facts.buddies[source.peer]?.trustsBack
            ? "gone"
            : null;
    case "channel": {
      const key = `${source.space}/${source.channel}`;
      if (facts.channelCursors && Object.hasOwn(facts.channelCursors, key)) {
        const cursor = facts.channelCursors[key];
        return cursor && channelMessageCursor(source) <= cursor ? "read" : null;
      }
      return null;
    }
    case "thread": {
      const key = `${source.space}/${source.thread}`;
      if (!facts.threadReads || !Object.hasOwn(facts.threadReads, key)) return null;
      const readAt = facts.threadReads[key];
      return readAt !== null && readAt >= source.createdAt ? "read" : null;
    }
    case "direct": {
      const mark = facts.directRead?.[source.peer];
      return mark &&
        ((mark.createdAt !== null && mark.createdAt >= source.createdAt) ||
          (mark.sequence !== null && !decimalAfter(source.sequence, mark.sequence)))
        ? "read"
        : null;
    }
    case "invite":
      return source.space !== null && facts.joinedSpaces?.has(source.space)
        ? "joined"
        : resolveInboxItem({ ...item, source: { ...source, type: "direct" } }, facts);
    case "call":
      return (facts.returnedCalls?.[source.peer] ?? 0) > source.endedAt ? "returned" : null;
    case "status":
      return item.kind === "backupStale" && facts.verifiedBackup
        ? "verified"
        : facts.viewedStatuses?.has(source.key)
          ? "read"
          : facts.resolvedStatuses?.has(source.key)
            ? "handled"
            : null;
  }
}
export function reconcileInbox(items: readonly InboxItem[], facts: InboxFacts): InboxItem[] {
  return items.map((item) => {
    if (item.outcome) return item;
    const outcome = resolveInboxItem(item, facts);
    return outcome ? { ...item, outcome } : item;
  });
}
export function inboxUnread(item: InboxItem): boolean {
  return item.manuallyUnread === true || (item.acknowledgedAt === null && item.outcome === null);
}
export function trimInbox(items: readonly InboxItem[], now: number): InboxItem[] {
  const seen = new Set<string>();
  return [...items]
    .filter((item) => item.at >= now - INBOX_AGE_MS && item.at <= now + INBOX_CLOCK_SKEW_MS)
    .sort((a, b) => b.at - a.at)
    .filter((item) => {
      if (seen.has(item.id)) return false;
      seen.add(item.id);
      return true;
    })
    .slice(0, INBOX_LIMIT);
}
/** Persist metadata only, even if a producer accidentally supplies a content excerpt. */
export function metadataInboxEvent(event: InboxEvent): InboxEvent {
  if (event.source.type === "report") return { ...event, actor: "", context: "", ext: {} };
  const privateContext =
    event.source.type === "direct" ||
    event.source.type === "invite" ||
    event.kind === "downloadComplete" ||
    event.kind === "downloadFailed";
  return privateContext ? { ...event, context: "" } : event;
}
export function ingestInbox(
  items: readonly InboxItem[],
  incoming: InboxEvent,
  now: number,
): InboxItem[] {
  const { backfilled, ...metadata } = metadataInboxEvent(incoming);
  const at =
    backfilled && metadata.source.type === "channel"
      ? Math.min(now, metadata.source.createdAt)
      : now;
  const event = { ...metadata, at };
  if (items.some((item) => item.id === event.id || item.receipts.includes(event.id)))
    return [...items];
  const coalesces = [
    "mention",
    "reply",
    "roleMention",
    "directMessage",
    "channelMessage",
    "roleChanged",
  ].includes(event.kind);
  const key = (source: InboxSource) =>
    source.type === "channel"
      ? `${source.space}/${source.channel}`
      : source.type === "thread"
        ? `${source.space}/${source.thread}`
        : source.type === "direct"
        ? source.peer
        : source.type === "status"
          ? source.route
          : null;
  const previous = coalesces
    ? items.find(
        (item) =>
          inboxUnread(item) &&
          item.receipts.length < INBOX_RECEIPT_LIMIT &&
          item.kind === event.kind &&
          Math.abs(event.at - item.at) < 60_000 &&
          key(item.source) === key(event.source),
      )
    : null;
  if (previous) {
    let source = event.source;
    let readSources: InboxItem["readSources"];
    if (
      previous.source.type === "channel" &&
      source.type === "channel" &&
      previous.source.createdAt > source.createdAt
    )
      source = previous.source;
    if (
      previous.source.type === "thread" &&
      source.type === "thread" &&
      previous.source.createdAt > source.createdAt
    )
      source = previous.source;
    if (previous.source.type === "direct" && source.type === "direct") {
      const incoming = source;
      const boundaries = [...(previous.readSources ?? [previous.source]), incoming];
      readSources = boundaries.filter(
        (boundary, index) =>
          !boundaries.some(
            (other, otherIndex) =>
              otherIndex !== index &&
              !decimalAfter(boundary.sequence, other.sequence) &&
              other.createdAt >= boundary.createdAt &&
              (other.sequence !== boundary.sequence ||
                other.createdAt !== boundary.createdAt ||
                otherIndex > index),
          ),
      );
      if (decimalAfter(previous.source.sequence, incoming.sequence)) source = previous.source;
      if (readSources.length === 1) {
        source = readSources[0];
        readSources = undefined;
      }
    }
    return trimInbox(
      items.map((item) =>
        item === previous
          ? {
              ...event,
              source,
              at: Math.max(item.at, event.at),
              ext: { ...item.ext, ...event.ext },
              id: item.id,
              count: item.count + 1,
              acknowledgedAt: null,
              outcome: null,
              receipts: [...item.receipts, event.id],
              ...(readSources ? { readSources } : {}),
            }
          : item,
      ),
      now,
    );
  }
  return trimInbox(
    [{ ...event, acknowledgedAt: null, outcome: null, count: 1, receipts: [event.id] }, ...items],
    now,
  );
}
export function actionableInbox(item: InboxItem): boolean {
  return !item.outcome && inboxDefinition(item.kind).action !== undefined;
}
export function inboxTimeGroup(at: number, now: number): "today" | "earlier" | "older" {
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  return at >= today.getTime()
    ? "today"
    : at >= today.getTime() - 7 * 86400_000
      ? "earlier"
      : "older";
}
function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
const text = (value: unknown, max = 500) => typeof value === "string" && value.length <= max;
/** Parse each item independently; malformed rows never poison their neighbours. */
export function parseInboxItem(value: unknown): InboxItem | null {
  if (
    !record(value) ||
    !text(value.id, 1000) ||
    typeof value.kind !== "string" ||
    !Object.hasOwn(INBOX_KINDS, value.kind) ||
    !Number.isSafeInteger(value.at) ||
    !text(value.actor) ||
    !text(value.context, 2000) ||
    !record(value.source) ||
    !record(value.ext) ||
    (value.acknowledgedAt !== null && !Number.isSafeInteger(value.acknowledgedAt)) ||
    (value.manuallyUnread !== undefined && value.manuallyUnread !== true) ||
    !Number.isSafeInteger(value.count) ||
    Number(value.count) < 1 ||
    !Array.isArray(value.receipts) ||
    value.receipts.length > 100 ||
    !value.receipts.every((id) => text(id, 1000)) ||
    (value.outcome !== null &&
      ![
        "accepted",
        "declined",
        "handled",
        "read",
        "returned",
        "joined",
        "added",
        "verified",
        "gone",
        "dismissed",
      ].includes(String(value.outcome)))
  )
    return null;
  const source = value.source;
  const definition = inboxDefinition(value.kind as InboxKind);
  const requiredSource =
    definition.action === "friend"
      ? "friend"
      : definition.action === "join"
        ? "join"
        : definition.action === "buddy"
          ? "buddy"
          : definition.action === "call"
            ? "call"
            : definition.action === "recheck"
              ? "status"
              : definition.action === "report"
                ? "report"
                : null;
  if (requiredSource && source.type !== requiredSource) return null;
  if (definition.category === "security" && source.type !== "status") return null;
  if (
    value.readSources !== undefined &&
    (source.type !== "direct" ||
      !Array.isArray(value.readSources) ||
      value.readSources.length < 1 ||
      value.readSources.length > 100 ||
      !value.readSources.every(
        (boundary) =>
          record(boundary) &&
          boundary.type === "direct" &&
          boundary.peer === source.peer &&
          typeof boundary.sequence === "string" &&
          /^\d{1,20}$/.test(boundary.sequence) &&
          Number.isSafeInteger(boundary.createdAt),
      ))
  )
    return null;
  const keys =
    source.type === "friend"
      ? ["peer", "requestId"]
      : source.type === "join"
        ? ["space", "peer"]
        : source.type === "ownJoin"
          ? ["space"]
          : source.type === "buddy"
            ? ["peer"]
            : source.type === "channel"
              ? ["space", "channel", "message"]
              : source.type === "thread"
                ? ["space", "channel", "thread", "message"]
                : source.type === "direct"
                ? ["peer", "sequence"]
                : source.type === "invite"
                  ? ["peer", "sequence"]
                  : source.type === "call"
                    ? ["peer", "callId"]
                    : source.type === "status"
                      ? ["key", "route"]
                      : source.type === "report"
                        ? ["space", "report"]
                        : null;
  if (!keys || !keys.every((key) => text(source[key], 1000))) return null;
  if (
    (source.type === "direct" || source.type === "invite") &&
    source.delivery !== undefined &&
    (typeof source.delivery !== "string" || !/^[a-f0-9]{32}$/.test(source.delivery))
  )
    return null;
  if (source.type === "invite" && source.space !== null && !text(source.space, 1000)) return null;
  if (
    source.type === "invite" &&
    source.linkHash !== undefined &&
    !/^[a-f0-9]{64}$/.test(String(source.linkHash))
  )
    return null;
  if (
    ["channel", "thread", "direct", "invite"].includes(String(source.type)) &&
    !Number.isSafeInteger(source.createdAt)
  )
    return null;
  if (source.type === "join" && !Number.isSafeInteger(source.requestedAt)) return null;
  if (
    source.type === "ownJoin" &&
    (!Number.isSafeInteger(source.requestedAt) ||
      !["approved", "declined"].includes(String(source.verdict)))
  )
    return null;
  if (source.type === "call" &&
    (!Number.isSafeInteger(source.endedAt) ||
      typeof source.video !== "boolean")) return null;
  if (
    (source.type === "direct" || source.type === "invite") &&
    !/^\d{1,20}$/.test(String(source.sequence))
  )
    return null;
  if (
    source.type === "status" &&
    (typeof source.route !== "string" ||
      !/^\/(settings|devices|spaces|people|messages)(\/|$)/.test(source.route))
  )
    return null;
  if (value.kind === "directMessage" || value.kind === "channelMessage") return null;
  const { backfilled: _transient, ...item } = metadataInboxEvent(
    value as unknown as InboxItem,
  ) as InboxItem;
  return {
    ...item,
    receipts: item.receipts.slice(-INBOX_RECEIPT_LIMIT),
    ...(item.readSources ? { readSources: item.readSources.slice(-INBOX_RECEIPT_LIMIT) } : {}),
  };
}
