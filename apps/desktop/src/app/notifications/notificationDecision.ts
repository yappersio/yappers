// When Hub notifies and with what (plan slice T5). Pure: the device's preferences, whether the
// window is focused and which conversation it shows go in; whether to raise a system notification
// and which sound to play come out (`null` when there is nothing to do). The rules:
//   - Do Not Disturb silences everything, and so does a muted Space or channel.
//   - A message in a Space channel, or a direct message, is news while the window is not focused
//     or that conversation is not the open one; in an open conversation of a focused window the
//     reader sees it arrive. A mention is a message that mentions the reader: the same rule, its
//     own sound.
//   - A friend request and its acceptance are always news.
//   - Voice join and leave cues are sounds only, for the voice channel the reader is in; they play
//     in a focused window too, since the call is what they belong to.
// The user's own messages and those of another device of the same account never get here: the
// watchers leave them out before asking.

import { isChannelOpen, isDirectOpen, type OpenConversation } from "./openConversation";
import {
  isChannelMuted,
  isSpaceMuted,
  soundsAudible,
  type NotificationPreferences,
} from "./notificationPreferences";
import type { SoundKind } from "./soundPalettes";

/** What the window shows and whether the reader can see it. */
export interface Attention {
  /** The window is focused and visible: not in the background, not hidden to the tray. */
  windowFocused: boolean;
  open: OpenConversation | null;
}

/** What to do about one piece of news. */
export interface Delivery {
  /** Raise a system notification. */
  toast: boolean;
  /** Play this sound, when there is one. */
  sound: SoundKind | null;
}

function delivery(
  preferences: NotificationPreferences,
  wantsToast: boolean,
  sound: SoundKind | null,
): Delivery | null {
  const toast = wantsToast && preferences.desktop;
  const audible = soundsAudible(preferences) ? sound : null;
  return toast || audible !== null ? { toast, sound: audible } : null;
}

function silenced(
  preferences: NotificationPreferences,
  spaceId?: string,
  channelId?: string,
): boolean {
  if (preferences.doNotDisturb) return true;
  if (spaceId === undefined) return false;
  return (
    isSpaceMuted(preferences, spaceId) ||
    (channelId !== undefined && isChannelMuted(preferences, spaceId, channelId))
  );
}

/**
 * Whether no news of this channel can come to anything: Do Not Disturb, a mute, or the desktop
 * notifications and the sounds both off. The watcher then does not even read the channel.
 */
export function channelIsSilent(
  preferences: NotificationPreferences,
  channel: { spaceId: string; channelId: string },
): boolean {
  return (
    silenced(preferences, channel.spaceId, channel.channelId) ||
    (!preferences.desktop && !soundsAudible(preferences))
  );
}

/** A new message by someone else in a Space text channel. */
export function decideChannelMessage(
  preferences: NotificationPreferences,
  attention: Attention,
  channel: { spaceId: string; channelId: string },
  mention: boolean,
): Delivery | null {
  if (silenced(preferences, channel.spaceId, channel.channelId)) return null;
  const { spaceId, channelId } = channel;
  const seen = attention.windowFocused && isChannelOpen(attention.open, spaceId, channelId);
  if (seen) return null;
  return delivery(preferences, true, mention ? "mention" : "message");
}

/** A new direct message from a friend. */
export function decideDirectMessage(
  preferences: NotificationPreferences,
  attention: Attention,
  peerAccountId: string,
): Delivery | null {
  if (silenced(preferences)) return null;
  if (attention.windowFocused && isDirectOpen(attention.open, peerAccountId)) return null;
  return delivery(preferences, true, "direct");
}

/** A friend request that arrived, or one of the reader's that was accepted. */
export function decideFriend(preferences: NotificationPreferences): Delivery | null {
  if (silenced(preferences)) return null;
  return delivery(preferences, true, "friendRequest");
}

/** Someone joined or left the voice channel the reader is in (a sound, never a notification). */
export function decideVoice(
  preferences: NotificationPreferences,
  channel: { spaceId: string; channelId: string },
  cue: "voiceJoin" | "voiceLeave",
): Delivery | null {
  if (silenced(preferences, channel.spaceId, channel.channelId)) return null;
  return delivery(preferences, false, cue);
}
