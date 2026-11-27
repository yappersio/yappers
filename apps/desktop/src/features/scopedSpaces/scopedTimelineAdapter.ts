// The Space channel's timeline adapter (design-system 6.46, 6.47, 10.2):
// pure functions that turn the store's newest-first message pages into what
// P1E's `HubTimeline` and its rows take -- groups in reading order, the
// collapsed runs of blocked authors' messages, author names, role labels,
// day keys and labels, the "New messages" divider's place, attachment card
// states and delivery ticks. No React, no store: the timeline component
// composes these, and the tests cover them directly.

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedAttachmentState, ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { AttachmentCardState } from "../../shared/ui/composite/HubAttachmentCard";
import { spaceDeliveryTick, type DeliveryTickState } from "../../shared/ui/composite/deliveryTickModel";
import {
  groupMessages,
  localDayKey,
  type GroupingAccessors,
  type MessageGroup,
} from "../../shared/ui/composite/messageGrouping";

import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";

export type ScopedMessageGroup = MessageGroup<ScopedMessage> & {
  /**
   * The messages in this group that open a run of locked (`keyPending`) messages (#168). It is
   * part of the group data so an unchanged group keeps one object, and a new message elsewhere
   * does not re-render every group.
   */
  keyPendingStarts?: ReadonlySet<string>;
};

const NO_KEY_PENDING_STARTS: ReadonlySet<string> = new Set();

/**
 * One item of the channel's timeline: an ordinary message group (`blocked`
 * null), or a run of consecutive messages whose authors the reader blocked
 * (plan slice S40), which collapses into one row the way Discord does;
 * `blocked` holds the run's own author groups, shown once the reader asks.
 * A run's key is its first message's, like every group's.
 */
export interface ScopedTimelineGroup extends ScopedMessageGroup {
  blocked: ScopedMessageGroup[] | null;
  /**
   * The group is one standalone thread's "started a thread" system line
   * (docs/design/threads.md): a row of its own with no author header, never
   * grouped with the author's messages.
   */
  threadLine?: true;
}

/**
 * Whether the channel timeline shows `message` as a "started a thread" system line: the first
 * message of a standalone thread, whose summary the reader has.
 */
export function isScopedThreadStartLine(message: ScopedMessage): boolean {
  return message.thread !== undefined && message.threadId === message.createOperationId;
}

/** A message's timeline key: its id, stable across edits and deletion. */
export function scopedMessageKey(message: ScopedMessage): string {
  return message.messageId;
}

/**
 * The accounts the reader blocked, from the canonical contacts (pure; memoise
 * it on the contacts). This, not a message's own `blockedAuthor` flag, says
 * who is blocked: cached pages keep the flag they were read with, so after
 * a Block or an Unblock only the contacts are current.
 */
export function scopedBlockedAuthors(contacts: readonly ContactSnapshot[]): ReadonlySet<string> {
  return new Set(contacts.filter((contact) => contact.state === "blocked").map((contact) => contact.accountId));
}

/**
 * Groups a newest-first page list (the store's order) into reading order:
 * the same author within five minutes of the group's first message, never
 * across a calendar day, and never across the "New messages" divider, which
 * opens a group of its own at `dividerBeforeId`. Consecutive messages from
 * `blockedAuthors` form one collapsed run instead, whoever of them wrote and
 * however far apart, broken only by a day or the divider. With `threadLines`,
 * each standalone thread's first message (`isScopedThreadStartLine`) is a
 * group of its own marked `threadLine`, which breaks its author's group.
 */
export function groupScopedMessages(
  newestFirst: readonly ScopedMessage[],
  dividerBeforeId: string | null,
  blockedAuthors: ReadonlySet<string>,
  dayOf: (timeMs: number) => string = localDayKey,
  threadLines = false,
): ScopedTimelineGroup[] {
  const oldestFirst = [...newestFirst].reverse();
  const accessors: GroupingAccessors<ScopedMessage> = {
    keyOf: scopedMessageKey,
    authorOf: (message) => message.authorAccountId,
    timeOf: (message) => message.createdAtMs,
    dayOf,
    breakBefore: (message) => message.messageId === dividerBeforeId,
  };
  const blocked = (message: ScopedMessage) => blockedAuthors.has(message.authorAccountId);
  const groups: ScopedTimelineGroup[] = [];
  let start = 0;
  while (start < oldestFirst.length) {
    const first = oldestFirst[start];
    const firstBlocked = blocked(first);
    let end = start + 1;
    while (end < oldestFirst.length) {
      const next = oldestFirst[end];
      if (blocked(next) !== firstBlocked) break;
      // A blocked run keeps its day and stops at the divider; ordinary groups break on their own.
      const breaks =
        firstBlocked &&
        (next.messageId === dividerBeforeId || dayOf(next.createdAtMs) !== dayOf(first.createdAtMs));
      if (breaks) break;
      end += 1;
    }
    const run = oldestFirst.slice(start, end);
    if (firstBlocked) {
      groups.push({
        key: scopedMessageKey(first),
        author: first.authorAccountId,
        startedAtMs: first.createdAtMs,
        messages: run,
        blocked: groupMessages(run, accessors),
      });
    } else if (threadLines && run.some(isScopedThreadStartLine)) {
      let segment: ScopedMessage[] = [];
      const flush = () => {
        for (const group of groupMessages(segment, accessors)) groups.push({ ...group, blocked: null });
        segment = [];
      };
      for (const message of run) {
        if (!isScopedThreadStartLine(message)) {
          segment.push(message);
          continue;
        }
        flush();
        groups.push({
          key: scopedMessageKey(message),
          author: message.authorAccountId,
          startedAtMs: message.createdAtMs,
          messages: [message],
          blocked: null,
          threadLine: true,
        });
      }
      flush();
    } else {
      for (const group of groupMessages(run, accessors)) groups.push({ ...group, blocked: null });
    }
    start = end;
  }
  const starts = scopedKeyPendingRunStarts(newestFirst);
  const startsFor = (messages: readonly ScopedMessage[]): ReadonlySet<string> => {
    const own = messages.filter((message) => starts.has(message.messageId));
    return own.length === 0
      ? NO_KEY_PENDING_STARTS
      : new Set(own.map((message) => message.messageId));
  };
  for (const group of groups) {
    group.keyPendingStarts = startsFor(group.messages);
    if (group.blocked !== null) {
      group.blocked = group.blocked.map((authorGroup) => ({
        ...authorGroup,
        keyPendingStarts: startsFor(authorGroup.messages),
      }));
    }
  }
  return groups;
}

/**
 * The messages that open a run of locked (`keyPending`) messages, in reading
 * order (#168). The input is the store's newest-first order, so runs are read
 * oldest-first and a run is marked on its first message; any other content
 * kind breaks a run. The timeline shows one (?) per run, on these messages.
 */
export function scopedKeyPendingRunStarts(newestFirst: readonly ScopedMessage[]): ReadonlySet<string> {
  const starts = new Set<string>();
  let previousLocked = false;
  for (let index = newestFirst.length - 1; index >= 0; index -= 1) {
    const locked = newestFirst[index].content.kind === "keyPending";
    if (locked && !previousLocked) starts.add(newestFirst[index].messageId);
    previousLocked = locked;
  }
  return starts;
}

function sameGroup(a: ScopedMessageGroup, b: ScopedMessageGroup): boolean {
  return a.key === b.key && a.author === b.author && a.startedAtMs === b.startedAtMs &&
    a.messages.length === b.messages.length &&
    a.messages.every((message, index) => message === b.messages[index]) &&
    sameStartSet(a.keyPendingStarts, b.keyPendingStarts);
}

function sameStartSet(
  a: ReadonlySet<string> | undefined,
  b: ReadonlySet<string> | undefined,
): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined || a.size !== b.size) return false;
  for (const id of a) if (!b.has(id)) return false;
  return true;
}

function sameTimelineGroup(a: ScopedTimelineGroup, b: ScopedTimelineGroup): boolean {
  if (!sameGroup(a, b) || a.threadLine !== b.threadLine) return false;
  if (a.blocked === null || b.blocked === null) return a.blocked === b.blocked;
  const other = b.blocked;
  return a.blocked.length === other.length && a.blocked.every((group, index) => sameGroup(group, other[index]));
}

/**
 * `next` with every group whose messages did not change replaced by its `previous` object
 * (pure; `previous` itself when nothing changed), so the timeline re-renders only the groups
 * a new message, an edit or a page actually touched.
 */
export function reuseScopedGroups(
  previous: readonly ScopedTimelineGroup[],
  next: ScopedTimelineGroup[],
): ScopedTimelineGroup[] {
  if (previous.length === 0) return next;
  const byKey = new Map(previous.map((group) => [group.key, group]));
  let changed = previous.length !== next.length;
  const reused = next.map((group, index) => {
    const kept = byKey.get(group.key);
    if (kept === undefined || !sameTimelineGroup(kept, group)) {
      changed = true;
      return group;
    }
    if (kept !== previous[index]) changed = true;
    return kept;
  });
  return changed ? reused : (previous as ScopedTimelineGroup[]);
}

/**
 * Whether a blocked run shows its messages: the reader showed any of them.
 * `revealed` holds message ids, so a run that grows or gains older messages
 * keeps its state.
 */
export function scopedBlockedRunShown(group: ScopedTimelineGroup, revealed: ReadonlySet<string>): boolean {
  return group.messages.some((message) => revealed.has(message.messageId));
}

/** `revealed` with `messageIds` shown or hidden again (pure; the same set when nothing changes). */
export function withRevealed(
  revealed: ReadonlySet<string>,
  messageIds: readonly string[],
  shown: boolean,
): ReadonlySet<string> {
  if (messageIds.every((id) => revealed.has(id) === shown)) return revealed;
  const next = new Set(revealed);
  for (const id of messageIds) {
    if (shown) next.add(id);
    else next.delete(id);
  }
  return next;
}

/**
 * Where the "New messages" divider goes when a channel opens with `unread`
 * messages the reader has not seen: above the oldest of the newest `unread`
 * loaded messages, or nowhere when nothing is unread. Other people's
 * messages only: the reader's own sends never count as new.
 */
export function scopedNewDividerId(
  newestFirst: readonly ScopedMessage[],
  unread: number,
  localAccountId: string,
): string | null {
  if (unread <= 0) return null;
  const candidates = newestFirst.slice(0, unread).filter((message) => message.authorAccountId !== localAccountId);
  return candidates.at(-1)?.messageId ?? null;
}

/** The key of the group that holds `messageId`, if loaded. */
export function scopedGroupKeyOf(groups: readonly ScopedMessageGroup[], messageId: string | null): string | null {
  if (messageId === null) return null;
  return groups.find((group) => group.messages.some((message) => message.messageId === messageId))?.key ?? null;
}

export interface ScopedAuthorNaming {
  localAccountId: string;
  /** The reader's own profile name, when set. */
  localName: string | null;
  /** "You": the reader without a profile name. */
  youLabel: string;
  contacts: readonly ContactSnapshot[];
  /** Members' own Space display names by account id (`scopedMemberNames`); absent until a card arrives. */
  memberNames: ReadonlyMap<string, string>;
}

export type ScopedAuthorKind = "self" | "contact" | "member" | "id";

export interface ScopedAuthor {
  name: string;
  kind: ScopedAuthorKind;
}

/** Anyone the Space names: a member, a voice participant (each with its own Space display name, S47). */
export interface ScopedNamedPerson {
  accountId: string;
  displayName: string | null;
}

const memberNamesByList = new WeakMap<readonly ScopedNamedPerson[], ReadonlyMap<string, string>>();

/** The Space display names people carry, by account id (pure); blank and missing names are left out. */
export function scopedMemberNames(people: readonly ScopedNamedPerson[]): ReadonlyMap<string, string> {
  const cached = memberNamesByList.get(people);
  if (cached) return cached;
  const names = new Map<string, string>();
  for (const person of people) {
    const name = person.displayName?.trim() ?? "";
    if (name.length > 0 && !names.has(person.accountId)) names.set(person.accountId, name);
  }
  memberNamesByList.set(people, names);
  return names;
}

const contactNamesByList = new WeakMap<readonly ContactSnapshot[], ReadonlyMap<string, string>>();

/**
 * Accepted friends' display names by account id, blank ones left out: built once per contacts
 * list (the canonical snapshot replaces the array when a contact changes), so naming a roster is
 * one lookup per member, not a scan of the contacts each (R4-D-02). Contact arrays are treated
 * as immutable: a list changed in place would keep its old map.
 */
export function acceptedContactNames(contacts: readonly ContactSnapshot[]): ReadonlyMap<string, string> {
  let names = contactNamesByList.get(contacts);
  if (names === undefined) {
    const built = new Map<string, string>();
    const seen = new Set<string>();
    for (const contact of contacts) {
      if (contact.state !== "accepted" || seen.has(contact.accountId)) continue;
      seen.add(contact.accountId);
      const display = contact.profile?.displayName.trim() ?? "";
      if (display.length > 0) built.set(contact.accountId, display);
    }
    names = built;
    contactNamesByList.set(contacts, names);
  }
  return names;
}

/**
 * A person's name wherever a Space shows one (design-system 10.2, Appendix
 * B; ADR 0039 as amended by S47), in one order: the reader's own profile
 * name (or "You"); an accepted friend's display name, the name the reader
 * knows them by; the member's own signed Space display name; else the
 * account id's 12-character prefix. An author who left has no member entry
 * and so falls back to the prefix.
 */
export function scopedAuthor(accountId: string, naming: ScopedAuthorNaming): ScopedAuthor {
  if (accountId === naming.localAccountId) {
    const own = naming.localName?.trim() ?? "";
    return { name: own.length > 0 ? own : naming.youLabel, kind: "self" };
  }
  const display = acceptedContactNames(naming.contacts).get(accountId);
  if (display !== undefined) return { name: display, kind: "contact" };
  const member = naming.memberNames.get(accountId);
  if (member !== undefined) return { name: member, kind: "member" };
  return { name: scopedAccountIdPrefix(accountId), kind: "id" };
}

/** Members by account id, for the per-group lookups of a timeline render. */
export function scopedMemberIndex(
  members: readonly ScopedSpaceMember[] | null,
): ReadonlyMap<string, ScopedSpaceMember> | null {
  return members === null ? null : new Map(members.map((member) => [member.accountId, member]));
}

export interface ScopedRoleLabels {
  owner: string;
  admin: string;
}

/**
 * An author's label (design-system 10.2): Owner for the Space's owner (known
 * from the Space summary), Admin for a system Admin, else the member's first
 * role by the Space's role order once the members and the roles are loaded;
 * null otherwise (no guess while either is missing).
 */
export function scopedRoleLabel(
  accountId: string,
  members: ReadonlyMap<string, ScopedSpaceMember> | null,
  roles: readonly ScopedRoleSummary[] | null,
  ownerAccountId: string | null,
  labels: ScopedRoleLabels,
): string | null {
  const member = members?.get(accountId);
  if (accountId === ownerAccountId || member?.isOwner === true) return labels.owner;
  if (member === undefined || roles === null) return null;
  if (member.isAdmin) return labels.admin;
  if (member.roleIds.length === 0) return null;
  const held = new Set(member.roleIds);
  return roles.find((role) => held.has(role.roleId))?.name ?? null;
}

/** The attachment card's state for the wire state (design-system 6.49). */
export function scopedAttachmentCardState(state: ScopedAttachmentState): AttachmentCardState {
  switch (state) {
    case "available":
      return "available";
    case "not_downloaded":
      return "downloadable";
    case "waiting":
    case "pending":
      return "transferring";
    case "invalid":
      return "unavailable";
  }
}

/** The Space double tick: only the reader's own messages carry one (owner decision 57). */
export function scopedDeliveryTick(message: ScopedMessage): DeliveryTickState | null {
  return spaceDeliveryTick(message.delivery);
}

/**
 * Whether the message can be edited by its author from this view. A GIF or
 * sticker message has no text to edit (review M8); it is deleted, not edited.
 */
export function scopedMessageMutable(message: ScopedMessage, localAccountId: string): boolean {
  const content = message.content;
  return message.authorAccountId === localAccountId && content.kind === "available"
    && (content.gif === undefined || content.gif === null) && content.gifInvalid !== true
    && (content.sticker === undefined || content.sticker === null);
}

/** The newest message the reader wrote that can still be edited (Up in an empty composer). */
export function scopedLastEditable(
  newestFirst: readonly ScopedMessage[],
  localAccountId: string,
): ScopedMessage | null {
  return newestFirst.find((message) => scopedMessageMutable(message, localAccountId)) ?? null;
}

export interface ScopedDayLabels {
  today: string;
  yesterday: string;
}

/** The date divider's weekday-and-date format for a locale (one per locale, not per group). */
export function scopedDayFormat(localeTag: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(localeTag, { weekday: "long", day: "numeric", month: "long" });
}

/**
 * The date divider's label: "Today", "Yesterday", else the weekday and date
 * in the reader's language (`format`), relative to `nowMs`.
 */
export function scopedDayLabel(
  timeMs: number,
  nowMs: number,
  format: Intl.DateTimeFormat,
  labels: ScopedDayLabels,
): string {
  const day = localDayKey(timeMs);
  if (day === localDayKey(nowMs)) return labels.today;
  const yesterday = new Date(nowMs);
  yesterday.setDate(yesterday.getDate() - 1);
  if (day === localDayKey(yesterday.getTime())) return labels.yesterday;
  return format.format(timeMs);
}

/** The short weekday, day and month of the date beside "Today" (one per locale). */
export function scopedDayDetailFormat(localeTag: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(localeTag, { weekday: "short", day: "numeric", month: "short" });
}

/**
 * The date written out beside "Today" and "Yesterday" (Relay's "THU 25
 * SEP"): weekday, day and month, short, in that order in every language;
 * null for an older day, whose label is the date already.
 */
export function scopedDayDetail(timeMs: number, nowMs: number, format: Intl.DateTimeFormat): string | null {
  const day = localDayKey(timeMs);
  const yesterday = new Date(nowMs);
  yesterday.setDate(yesterday.getDate() - 1);
  if (day !== localDayKey(nowMs) && day !== localDayKey(yesterday.getTime())) return null;
  const parts = format.formatToParts(timeMs);
  const part = (type: Intl.DateTimeFormatPartTypes) => parts.find((entry) => entry.type === type)?.value ?? "";
  return [part("weekday"), part("day"), part("month")]
    .filter((value) => value.length > 0)
    .join(" ")
    .replace(/\./g, "");
}

/** A message time as the concept mockups show it: 24-hour "18:02" in every locale. */
export function scopedTimeFormat(localeTag: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(localeTag, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
}

/** A two-line excerpt source: the message text with runs of whitespace folded. */
export function scopedExcerpt(message: ScopedMessage): string {
  if (message.content.kind !== "available") return "";
  const text = message.content.text ?? message.content.attachments.map((file) => file.fileName).join(", ");
  return text.replace(/\s+/g, " ").trim();
}
