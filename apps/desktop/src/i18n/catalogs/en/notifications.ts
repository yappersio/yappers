// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Notifications",
  title: "Notifications",
  pushLabel: "Wake-up push",
  pushHint: "Gets new messages while Yappers is closed. No message content is sent.",
  pushPrivacy: "Off by default in privacy mode.",
  pushUnsupported: "Wake-up push is unavailable.",
  pushEnabled: "Wake-up push turned on.",
  pushDisabled: "Wake-up push turned off.",
  pushFailed: "Wake-up push could not be updated. Try again.",
  pushPending: "Updating wake-up push…",

  mobileSystemTitle: "System notifications",
  mobileEnable: "Show system notifications",
  mobileChannelName: "Messages and friend requests",
  mobileHiddenBody: "You have new activity in Yappers.",
  mobileSilentChannelName: "Silent messages and friend requests",
  mobileCallChannelName: "Incoming calls",
  mobileTransferChannel: "File transfers",
  mobileTransferTitle: "Transferring files",
  mobileTransferBody: (count: string): string =>
    count === "1" ? "1 transfer in progress" : `${count} transfers in progress`,
  backgroundConnection: "Stay connected in the background",
  backgroundConnectionDescription: "Faster delivery while Yappers is in the background. Keeps a notification showing and uses more battery.",
  batteryOptimized: "Android may stop Yappers in the background to save battery.",
  batteryOptimizedAction: "Allow",
  mobilePermissionLoading: "Checking system notification permission…",
  mobilePermissionAllowed: "System notifications are allowed.",
  mobilePermissionBlocked: "System notifications are blocked. Allow them here or in Android settings.",
  mobileChannelBlocked: "One or more notification channels are blocked in Android settings.",
  mobilePermissionFailed: "System notification settings couldn't be read. Try Android settings.",
  mobilePermissionRequest: "Allow notifications",
  mobileOpenSystemSettings: "Open Android settings",
  mobileFullScreenCalls: "Lets calls show on the locked screen",
  mobileFullScreenAction: "Open settings",


  iosOpenSystemSettings: "Open iOS settings",
  iosPermissionBlocked: "System notifications are blocked. Allow them here or in iOS settings.",
  iosPermissionFailed: "Notification settings couldn't be read. Try iOS settings.",
  iosSoundLimited: "Notification sounds are off in iOS settings.",
  iosDeliveryScope: "Depends on iOS and wake-up push.",
  iosSoundScope: "Notification sounds follow iOS settings.",
  mobileSystemUnavailable: "System notifications aren't available yet. Sounds below play while Yappers is open.",
  mobileDoNotDisturbDescription: "Silences notifications here. Interface sounds and touch feedback stay on.",
  haptics: "Haptic feedback",

  description:
    "Notifications, sounds and Do Not Disturb on this device.",
  desktop: "Show desktop notifications",

  showContent: "Show message content",
  showContentDescription:
    "Off: notifications only say there's a new message.",
  soundsGroup: "Sounds",
  sounds: "Play notification sounds",

  volume: "Volume",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Play a test sound",
  uiSoundsGroup: "Interface sounds",
  uiSounds: "Play interface sounds",

  uiVolume: "Interface volume",
  clickSounds: "Play click sounds on buttons",

  doNotDisturb: "Do Not Disturb",
  doNotDisturbDescription:
    "Silences all notifications here. Interface sounds and unread counts stay.",

  spaceNotifications: "Notifications",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "All messages";
      case "mentions":
        return "Only mentions";
      case "nothing":
        return "Nothing";
    }
  },
  muteChannel: "Mute channel",
  mute: {
    mute: "Mute",
    unmute: "Unmute",
    muteChannel: "Mute channel",
    unmuteChannel: "Unmute channel",
    muteChat: "Mute chat",
    unmuteChat: "Unmute chat",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 minutes";
        case "1h":
          return "1 hour";
        case "8h":
          return "8 hours";
        case "24h":
          return "24 hours";
        case "forever":
          return "Until I turn it back on";
      }
    },
    /** `remaining` is null for a mute that lasts until it is turned back on. */
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string =>
      remaining === null
        ? "Muted \u{b7} until you turn it back on"
        : `Muted \u{b7} ${remaining.amount} ${remaining.unit === "minutes" ? "min" : "h"} left`,
  },
  conversationGone: "That conversation is no longer available.",
  muteLimitReached: "Too many muted Spaces or channels. Unmute one to mute another.",
  toast: {
    newMessage: "New message",
    newMention: "New mention",
    inviteLink: "Invite link",
    friendCode: "Friend code",
    code: "Code",
    newMessages: (count: string): string => `${count} new messages`,
    summaryBody: (count: string, text: string): string => `${count} new messages \u{00b7} ${text}`,
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} mentioned you: ${text}`,
    unknownActor: "Unknown person",
    friendRequestTitle: "New friend request",
    friendRequestBody: (name: string): string => `${name} wants to be your friend.`,
    friendRequestsTitle: "New friend requests",
    friendRequestsBody: (count: string): string => `${count} people want to be your friends.`,
    friendAcceptedTitle: "Friend request accepted",
    friendAcceptedBody: (name: string): string => `${name} accepted your friend request.`,
    lockedTitle: "Yappers",
    lockedBody: "You have new activity. Unlock Yappers to see it.",
    untitledGroup: "Group chat",
  },
};
