// Yapp reminders on screen (2026-11-29). The host keeps every reminder a Yapp set
// (`src-tauri/src/webxdc/notify.rs`) and sends what came due as one `yapp-reminders-due` event;
// this module decides what shows, under the same rules as every other notice, then acknowledges
// the event so the host removes those reminders (nothing is lost if the window never heard it):
//   - "Show desktop notifications" off, or Do Not Disturb: nothing.
//   - A muted DM, group chat, Space or channel silences the reminders of its Yapps. A Space's level
//     ("only mentions") does not: the person set the reminder.
//   - The title is a fixed host label the Yapp cannot write: "Yapp · <name> · <chat>". The
//     reminder's own words go in the body, and only while "Show message content" is on.
//   - The app lock shows the one locked notice; a locked chat's reminder shows the content-free
//     notice, its click kept only while the Locked chats entry shows. A missed summary covering a
//     locked chat names no Yapp.
//   - A window that hears the event long after the host sent it (a paused phone webview) shows
//     what it carries as missed: never a late burst.
// A tap opens the chat and then the Yapp (`yapp` in the target; `pendingOpen` in the Yapp store).

import { listen } from "@tauri-apps/api/event";

import { acknowledgeYappReminders } from "../../bridge/webxdcBridge";
import { readChatPreferences } from "../../features/groups/chatPreferences";
import type { MessageCatalog } from "../../i18n/types";
import { chatMuted } from "./muteMenu";
import type { NoticeTarget } from "./noticeTarget";
import {
  isChannelMuted,
  isSpaceMuted,
  type NotificationPreferences,
} from "./notificationPreferences";
import type { Notice } from "./notificationText";

export const YAPP_REMINDERS_EVENT = "yapp-reminders-due";

/** A reminder heard later than this after the host took it is shown as missed. */
export const STALE_EVENT_MS = 10 * 60 * 1_000;

export type ReminderPlace =
  | { kind: "direct"; peerAccountId: string; message: string }
  | { kind: "channel"; spaceId: string; channelId: string; message: string };

export interface FiredReminder {
  instance: string;
  /** The Yapp's own id: with `instance`, the key the window acknowledges and dedupes by. */
  id: string;
  app: string;
  title: string;
  body: string;
  target: ReminderPlace;
}

export interface MissedGroup {
  instance: string;
  app: string;
  target: ReminderPlace;
  count: number;
}

export interface MissedReminders {
  count: number;
  groups: MissedGroup[];
}

export interface RemindersDueEvent {
  takenAtMs: number;
  fire: FiredReminder[];
  missed: MissedReminders | null;
  /** `[instance, id]` of every reminder the event covers, for the acknowledgement. */
  keys: Array<[string, string]>;
}

type ReminderCopy = Pick<
  MessageCatalog["webxdc"],
  "reminderTitle" | "reminderHidden" | "remindersMissedTitle" | "remindersMissedBody"
>;

export interface ReminderFacts {
  preferences: NotificationPreferences;
  /** The chats muted in this account's chat preferences (`dm:<peer>`, `group:<id>`). */
  mutedChats: readonly string[];
  now: number;
  copy: ReminderCopy;
  /** The app is locked: every notice is the locked one. */
  appLocked: boolean;
  /** The chat lock covers this chat now (`dm:<peer>` or `group:<space>`). */
  chatLocked(chatKey: string): boolean;
  /** The Locked chats entry is hidden: a locked chat's notice opens nothing. */
  entryHidden: boolean;
  /** How this device names the chat: the friend, the group, or "Space › #channel". */
  chatName(target: ReminderPlace): string;
  /** The locked notices' words. */
  lockCopy: { lockedTitle: string; lockedBody: string; noticeOne: string };
}

const HEX = /^[0-9a-f]{1,128}$/u;
const MAX_KEYS = 2_048;

function text(value: unknown, max: number): value is string {
  return typeof value === "string" && value.length <= max;
}

function place(value: unknown): ReminderPlace | null {
  if (typeof value !== "object" || value === null) return null;
  const fields = value as Record<string, unknown>;
  if (fields.kind === "direct" && text(fields.peerAccountId, 128) && HEX.test(fields.peerAccountId) && text(fields.message, 128)) {
    return { kind: "direct", peerAccountId: fields.peerAccountId, message: fields.message };
  }
  if (fields.kind === "channel" && text(fields.spaceId, 128) && HEX.test(fields.spaceId) && text(fields.channelId, 128)
    && HEX.test(fields.channelId) && text(fields.message, 128)) {
    return { kind: "channel", spaceId: fields.spaceId, channelId: fields.channelId, message: fields.message };
  }
  return null;
}

function instanceId(value: unknown): value is string {
  return text(value, 64) && HEX.test(value);
}

/** The event as the host sent it; anything malformed is dropped. */
export function parseRemindersDue(value: unknown): RemindersDueEvent | null {
  if (typeof value !== "object" || value === null) return null;
  const fields = value as Record<string, unknown>;
  if (typeof fields.takenAtMs !== "number" || !Array.isArray(fields.fire)) return null;
  const fire: FiredReminder[] = [];
  for (const entry of fields.fire.slice(0, 256) as unknown[]) {
    if (typeof entry !== "object" || entry === null) continue;
    const item = entry as Record<string, unknown>;
    const target = place(item.target);
    if (target === null || !instanceId(item.instance) || !text(item.id, 256) || !text(item.app, 200)
      || !text(item.title, 200) || !text(item.body, 400)) continue;
    fire.push({ instance: item.instance, id: item.id, app: item.app, title: item.title, body: item.body, target });
  }
  let missed: MissedReminders | null = null;
  if (typeof fields.missed === "object" && fields.missed !== null) {
    const item = fields.missed as Record<string, unknown>;
    if (typeof item.count === "number" && item.count > 0 && Array.isArray(item.groups)) {
      const groups: MissedGroup[] = [];
      for (const raw of (item.groups as unknown[]).slice(0, 64)) {
        if (typeof raw !== "object" || raw === null) continue;
        const group = raw as Record<string, unknown>;
        const target = place(group.target);
        if (target === null || !instanceId(group.instance) || !text(group.app, 200)
          || typeof group.count !== "number" || group.count < 1) continue;
        groups.push({ instance: group.instance, app: group.app, target, count: group.count });
      }
      missed = { count: item.count, groups };
    }
  }
  const keys: Array<[string, string]> = Array.isArray(fields.keys)
    ? (fields.keys as unknown[]).slice(0, MAX_KEYS).filter((key): key is [string, string] =>
      Array.isArray(key) && key.length === 2 && instanceId(key[0]) && text(key[1], 256))
    : [];
  return { takenAtMs: fields.takenAtMs, fire, missed, keys };
}

/** The chat key a target's lock and mute are kept under. */
export function reminderChatKey(target: ReminderPlace): string {
  return target.kind === "direct" ? `dm:${target.peerAccountId}` : `group:${target.spaceId}`;
}

/** Whether a reminder of `target` may notify now: not silenced, its chat and Space not muted. */
export function reminderOpen(target: ReminderPlace, facts: Pick<ReminderFacts, "preferences" | "mutedChats" | "now">): boolean {
  const { preferences, mutedChats, now } = facts;
  if (!preferences.desktop || preferences.doNotDisturb) return false;
  if (target.kind === "direct") return !chatMuted(preferences, mutedChats, reminderChatKey(target));
  return !isSpaceMuted(preferences, target.spaceId, now)
    && !isChannelMuted(preferences, target.spaceId, target.channelId, now)
    && !chatMuted(preferences, mutedChats, reminderChatKey(target));
}

/** The tap target: the conversation, and the Yapp to open there. */
export function reminderTarget(target: ReminderPlace, instance: string): NoticeTarget {
  return target.kind === "direct"
    ? { kind: "direct", peerAccountId: target.peerAccountId, yapp: instance }
    : { kind: "channel", spaceId: target.spaceId, channelId: target.channelId, yapp: instance };
}

/** A reminder's own words as one body: its title, then its text when it has one. */
export function reminderBody(title: string, body: string): string {
  return body === "" ? title : `${title} — ${body}`;
}

function lockedNotice(facts: ReminderFacts): Notice {
  return { title: facts.lockCopy.lockedTitle, body: facts.lockCopy.lockedBody };
}

/** The notices one event shows: each on-time reminder that may notify, then one missed summary. */
export function reminderNotices(event: RemindersDueEvent, facts: ReminderFacts): Notice[] {
  const { copy, preferences } = facts;
  const stale = facts.now - event.takenAtMs > STALE_EVENT_MS;
  const notices: Notice[] = [];
  const late: MissedGroup[] = [];
  for (const reminder of event.fire) {
    if (!reminderOpen(reminder.target, facts)) continue;
    if (stale) {
      late.push({ instance: reminder.instance, app: reminder.app, target: reminder.target, count: 1 });
      continue;
    }
    const target = reminderTarget(reminder.target, reminder.instance);
    if (facts.appLocked) {
      notices.push(lockedNotice(facts));
    } else if (facts.chatLocked(reminderChatKey(reminder.target))) {
      notices.push({
        title: facts.lockCopy.lockedTitle,
        body: facts.lockCopy.noticeOne,
        ...(facts.entryHidden ? {} : { target }),
        locked: true,
      });
    } else {
      notices.push({
        title: copy.reminderTitle(reminder.app, facts.chatName(reminder.target)),
        body: preferences.showContent ? reminderBody(reminder.title, reminder.body) : copy.reminderHidden,
        target,
      });
    }
  }
  const missed = event.missed;
  const listed = missed?.groups ?? [];
  // Reminders past the listed Yapps are counted, never named.
  const unlisted = missed === null ? 0 : Math.max(0, missed.count - listed.reduce((sum, group) => sum + group.count, 0));
  const groups = [...late, ...listed.filter((group) => reminderOpen(group.target, facts))];
  const count = groups.reduce((sum, group) => sum + group.count, 0) + (preferencesOpen(facts) ? unlisted : 0);
  if (count === 0) return notices;
  if (facts.appLocked) {
    notices.push(lockedNotice(facts));
    return notices;
  }
  const lockedChat = groups.some((group) => facts.chatLocked(reminderChatKey(group.target)));
  const apps = lockedChat ? [] : [...new Set(groups.map((group) => group.app))].slice(0, 3);
  // A summary opens its Yapp only when every reminder it counts is from that one instance.
  const first = groups[0];
  const one = first !== undefined && unlisted === 0 && groups.every((group) => group.instance === first.instance);
  const opens = one && !(lockedChat && facts.entryHidden);
  notices.push({
    title: copy.remindersMissedTitle,
    body: copy.remindersMissedBody(count, apps.join(", ")),
    ...(opens ? { target: reminderTarget(first.target, first.instance) } : {}),
  });
  return notices;
}

/** Whether anything at all may notify (for reminders the summary only counts). */
function preferencesOpen(facts: Pick<ReminderFacts, "preferences">): boolean {
  return facts.preferences.desktop && !facts.preferences.doNotDisturb;
}

/** Events heard within this window of each other are shown as one (a phone resuming hears every
 * event the host sent meanwhile at once: one missed summary, never one each). */
export const COALESCE_MS = 250;
/** The most acknowledgement keys remembered as handled in one session. */
const MAX_HANDLED = 4_096;

function keyOf(instance: string, id: string): string {
  return `${instance}\u0000${id}`;
}

/**
 * Several events as one, leaving out what this session already handled (a reminder offered again
 * because its acknowledgement was lost is never shown twice). Every key stays, to acknowledge.
 */
export function coalesceReminderEvents(
  events: readonly RemindersDueEvent[],
  handled: ReadonlySet<string>,
): RemindersDueEvent {
  const fire: FiredReminder[] = [];
  const groups = new Map<string, MissedGroup>();
  let count = 0;
  const keys: Array<[string, string]> = [];
  for (const event of events) {
    keys.push(...event.keys);
    fire.push(...event.fire.filter((reminder) => !handled.has(keyOf(reminder.instance, reminder.id))));
    // A summary is per event: one whose every key was handled already is left out whole.
    if (event.missed !== null && !event.keys.every(([instance, id]) => handled.has(keyOf(instance, id)))) {
      count += event.missed.count;
      for (const group of event.missed.groups) {
        const held = groups.get(group.instance);
        groups.set(group.instance, held === undefined ? { ...group } : { ...held, count: held.count + group.count });
      }
    }
  }
  return {
    takenAtMs: Math.min(...events.map((event) => event.takenAtMs)),
    fire,
    missed: count > 0 ? { count, groups: [...groups.values()] } : null,
    keys,
  };
}

/**
 * Shows the reminders the host sends for `accountId` until the returned stop is called, and
 * acknowledges each event once handled. `show` is the platform's notifier; `facts` is read when
 * an event arrives.
 */
export function startYappReminders(
  accountId: string,
  show: (notice: Notice) => void,
  facts: () => Omit<ReminderFacts, "mutedChats">,
  acknowledge: (keys: Array<[string, string]>) => Promise<void> = acknowledgeYappReminders,
): () => void {
  let stopped = false;
  let unlisten: (() => void) | null = null;
  const handled = new Set<string>();
  let queued: RemindersDueEvent[] = [];
  let timer: ReturnType<typeof setTimeout> | null = null;
  const flush = () => {
    timer = null;
    const events = queued;
    queued = [];
    if (stopped || events.length === 0) return;
    const event = coalesceReminderEvents(events, handled);
    const notices = reminderNotices(event, { ...facts(), mutedChats: readChatPreferences(accountId).muted });
    for (const notice of notices) show(notice);
    for (const [instance, id] of event.keys) {
      handled.add(keyOf(instance, id));
      if (handled.size > MAX_HANDLED) handled.delete(handled.values().next().value!);
    }
    if (event.keys.length > 0) void acknowledge(event.keys).catch(() => undefined);
  };
  void listen<unknown>(YAPP_REMINDERS_EVENT, (message) => {
    if (stopped) return;
    const event = parseRemindersDue(message.payload);
    if (event === null) return;
    queued.push(event);
    timer ??= setTimeout(flush, COALESCE_MS);
  }).then(
    (stop) => {
      if (stopped) stop();
      else unlisten = stop;
    },
    () => undefined,
  );
  return () => {
    stopped = true;
    if (timer !== null) clearTimeout(timer);
    unlisten?.();
  };
}
