// Yapp reminders on screen (2026-11-29). The host keeps every reminder a Yapp set
// (`src-tauri/src/webxdc/notify.rs`) and sends what came due as one `yapp-reminders-due` event;
// this module decides what shows, under the same rules as every other notice:
//   - "Show desktop notifications" off, or Do Not Disturb: nothing.
//   - A muted DM, group chat, Space or channel silences the reminders of its Yapps. A Space's level
//     ("only mentions") does not: the person set the reminder.
//   - "Show message content" off: the Yapp's name stays, the reminder's words do not.
//   - The app lock and a chat lock are the host's (`system_notification.rs` rewrites the notice
//     for a locked chat by its target, and every notice while the app is locked).
//   - A window that hears the event long after the host sent it (a paused phone webview) shows
//     what it carries as missed: never a late burst.
// The title always starts with the Yapp's name, so a Yapp cannot speak in the host's voice. A tap
// opens the chat and then the Yapp (`yapp` in the target; `pendingOpen` in the Yapp store).

import { listen } from "@tauri-apps/api/event";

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
  app: string;
  title: string;
  body: string;
  target: ReminderPlace;
}

export interface MissedReminders {
  count: number;
  apps: string[];
  instance: string | null;
  target: ReminderPlace | null;
}

export interface RemindersDueEvent {
  takenAtMs: number;
  fire: FiredReminder[];
  missed: MissedReminders | null;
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
}

const HEX = /^[0-9a-f]{1,128}$/u;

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
    if (target === null || !text(item.instance, 64) || !HEX.test(item.instance) || !text(item.app, 200)
      || !text(item.title, 200) || !text(item.body, 400)) continue;
    fire.push({ instance: item.instance, app: item.app, title: item.title, body: item.body, target });
  }
  let missed: MissedReminders | null = null;
  if (typeof fields.missed === "object" && fields.missed !== null) {
    const item = fields.missed as Record<string, unknown>;
    if (typeof item.count === "number" && item.count > 0 && Array.isArray(item.apps)) {
      missed = {
        count: item.count,
        apps: (item.apps as unknown[]).filter((app): app is string => text(app, 200)).slice(0, 3),
        instance: text(item.instance, 64) && HEX.test(item.instance) ? item.instance : null,
        target: place(item.target),
      };
    }
  }
  return { takenAtMs: fields.takenAtMs, fire, missed };
}

/** Whether a reminder of `target` may notify now: not silenced, its chat and Space not muted. */
export function reminderOpen(target: ReminderPlace, facts: Pick<ReminderFacts, "preferences" | "mutedChats" | "now">): boolean {
  const { preferences, mutedChats, now } = facts;
  if (!preferences.desktop || preferences.doNotDisturb) return false;
  if (target.kind === "direct") return !chatMuted(preferences, mutedChats, `dm:${target.peerAccountId}`);
  return !isSpaceMuted(preferences, target.spaceId, now)
    && !isChannelMuted(preferences, target.spaceId, target.channelId, now)
    && !chatMuted(preferences, mutedChats, `group:${target.spaceId}`);
}

/** The tap target: the conversation, and the Yapp to open there. */
export function reminderTarget(target: ReminderPlace, instance: string): NoticeTarget {
  return target.kind === "direct"
    ? { kind: "direct", peerAccountId: target.peerAccountId, yapp: instance }
    : { kind: "channel", spaceId: target.spaceId, channelId: target.channelId, yapp: instance };
}

/** The notices one event shows: each on-time reminder that may notify, then one missed summary. */
export function reminderNotices(event: RemindersDueEvent, facts: ReminderFacts): Notice[] {
  const { copy, preferences } = facts;
  const stale = facts.now - event.takenAtMs > STALE_EVENT_MS;
  const notices: Notice[] = [];
  const late: Array<{ instance: string; app: string; target: ReminderPlace }> = [];
  for (const reminder of event.fire) {
    if (!reminderOpen(reminder.target, facts)) continue;
    if (stale) {
      late.push(reminder);
      continue;
    }
    notices.push({
      title: copy.reminderTitle(reminder.app, reminder.title),
      body: preferences.showContent ? reminder.body : copy.reminderHidden,
      target: reminderTarget(reminder.target, reminder.instance),
    });
  }
  const missedTarget = event.missed?.target ?? null;
  const missedCounts = event.missed !== null && (missedTarget === null || reminderOpen(missedTarget, facts));
  const count = late.length + (missedCounts ? event.missed!.count : 0);
  if (count > 0) {
    const apps = [...new Set([...late.map((reminder) => reminder.app), ...(missedCounts ? event.missed!.apps : [])])].slice(0, 3);
    // A summary opens its Yapp only when every reminder it counts is from that one instance.
    const sources: Array<{ instance: string | null; target: ReminderPlace | null }> = late.map((reminder) => ({
      instance: reminder.instance,
      target: reminder.target,
    }));
    if (missedCounts) sources.push({ instance: event.missed!.instance, target: missedTarget });
    const first = sources[0];
    const one = first !== undefined && first.instance !== null && first.target !== null
      && sources.every((source) => source.instance === first.instance);
    notices.push({
      title: copy.remindersMissedTitle,
      body: copy.remindersMissedBody(count, apps.join(", ")),
      ...(one ? { target: reminderTarget(first.target!, first.instance!) } : {}),
    });
  }
  return notices;
}

/**
 * Shows the reminders the host sends for `accountId` until the returned stop is called. `show` is
 * the platform's notifier; `facts` is read when an event arrives.
 */
export function startYappReminders(
  accountId: string,
  show: (notice: Notice) => void,
  facts: () => Omit<ReminderFacts, "mutedChats">,
): () => void {
  let stopped = false;
  let unlisten: (() => void) | null = null;
  void listen<unknown>(YAPP_REMINDERS_EVENT, (message) => {
    if (stopped) return;
    const event = parseRemindersDue(message.payload);
    if (event === null) return;
    const current = facts();
    const notices = reminderNotices(event, { ...current, mutedChats: readChatPreferences(accountId).muted });
    for (const notice of notices) show(notice);
  }).then(
    (stop) => {
      if (stopped) stop();
      else unlisten = stop;
    },
    () => undefined,
  );
  return () => {
    stopped = true;
    unlisten?.();
  };
}
