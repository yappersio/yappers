// The Edit channel form's rules (test round 1, T29b), pure: what a topic may
// hold, and which of the name, topic and icon the form changed. Only a changed
// field goes to `scoped_update_channel`, so a form that changed nothing sends
// nothing, and an edit never resets a field another editor changed meanwhile.

import type { ScopedChannelSummary, ScopedChannelUpdate } from "../../bridge/scopedSpacesBridge";
import type { MessageCatalog } from "../../i18n/types";

/** A channel topic is at most this many UTF-8 bytes on the wire (`ROOM_CHANNEL_TOPIC_BYTES`). */
export const CHANNEL_TOPIC_MAX_BYTES = 1_024;

/**
 * A topic as the wire takes it: a line feed is the only control character a
 * topic may hold and its only line break, and the ends are trimmed as the
 * backend trims them. Anything else a paste brings along is dropped.
 */
export function normalizeChannelTopic(text: string): string {
  return text
    .replace(/\r\n?/gu, "\n")
    .replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/gu, "")
    .trim();
}

/** The topic field's error line, else `null`: a topic that fits the wire. */
export function channelTopicError(topic: string, messages: MessageCatalog): string | null {
  if (new TextEncoder().encode(normalizeChannelTopic(topic)).length > CHANNEL_TOPIC_MAX_BYTES) {
    return messages.spaceManage.channelTopicTooLong;
  }
  return null;
}

/** What the Edit channel form holds. */
export interface ChannelDraft {
  name: string;
  topic: string;
  icon: string | null;
  /** #214: a voice or app channel's own chat, a text channel id; `null` for none (chat off). */
  chat?: string | null;
}

type EditedChannel = Pick<ScopedChannelSummary, "name" | "topic" | "icon">
  & Partial<Pick<ScopedChannelSummary, "channelType" | "chatChannelId">>;

/** Whether `channel` names a chat of its own: a voice channel's call chat, an app channel's chat. */
export function channelHasChatSetting(channel: Partial<Pick<ScopedChannelSummary, "channelType">>): boolean {
  return channel.channelType === "voice" || channel.channelType === "app";
}

/** The form's starting point: the channel as the list shows it. */
export function channelDraftOf(channel: EditedChannel): ChannelDraft {
  return {
    name: channel.name,
    topic: channel.topic ?? "",
    icon: channel.icon,
    chat: channel.chatChannelId ?? null,
  };
}

/** Whether the draft differs from `channel` in any field, as the wire would see it. */
export function channelDraftChanged(channel: EditedChannel, draft: ChannelDraft): boolean {
  return channelUpdateFor(channel, draft) !== null || channelChatChange(channel, draft) !== null;
}

/**
 * The chat the form sets (`scoped_set_channel_chat`), else `null` when it is unchanged or the
 * channel names none of its own. `{ chat: null }` turns the chat off.
 */
export function channelChatChange(channel: EditedChannel, draft: ChannelDraft): { chat: string | null } | null {
  if (!channelHasChatSetting(channel)) return null;
  const chat = draft.chat ?? null;
  return chat === (channel.chatChannelId ?? null) ? null : { chat };
}

/** The fields of `draft` that differ from `channel`, else `null` when none does. An emptied topic and a removed icon clear theirs. */
export function channelUpdateFor(
  channel: Pick<ScopedChannelSummary, "name" | "topic" | "icon">,
  draft: ChannelDraft,
): ScopedChannelUpdate | null {
  const update: ScopedChannelUpdate = {};
  const name = draft.name.trim();
  if (name !== channel.name) update.name = name;
  const topic = normalizeChannelTopic(draft.topic);
  if (topic !== (channel.topic ?? "")) update.topic = topic;
  if (draft.icon !== channel.icon) update.icon = draft.icon;
  return Object.keys(update).length === 0 ? null : update;
}
