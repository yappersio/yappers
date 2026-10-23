// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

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
  mobileDescription: "System notifications and sound preferences on this device.",
  mobileSystemTitle: "System notifications",
  mobileEnable: "Show system notifications",
  mobileChannelName: "Messages and friend requests",
  mobileHiddenBody: "You have new activity in Yappers.",
  mobileSilentChannelName: "Silent messages and friend requests",
  mobileCallChannelName: "Incoming calls",
  backgroundConnection: "Background connection",
  backgroundConnectionDescription: "Messages and calls arrive while Yappers is closed. Uses more battery.",
  batteryOptimized: "Android may stop Yappers in the background to save battery.",
  batteryOptimizedAction: "Allow",
  mobilePermissionLoading: "Checking system notification permission…",
  mobilePermissionAllowed: "System notifications are allowed.",
  mobilePermissionBlocked: "System notifications are blocked. Allow them here or in Android settings.",
  mobileChannelBlocked: "One or more notification channels are blocked in Android settings.",
  mobilePermissionFailed: "System notification settings couldn't be read. Try Android settings.",
  mobilePermissionRequest: "Allow notifications",
  mobileOpenSystemSettings: "Open Android settings",
  mobileDeliveryScope: "Depends on Android and wake-up push. Reopen Yappers after a force stop.",
  mobileSoundScope: "Notifications use Android's sound. Volume 0 below mutes them too.",
  iosOpenSystemSettings: "Open iOS settings",
  iosPermissionBlocked: "System notifications are blocked. Allow them here or in iOS settings.",
  iosPermissionFailed: "Notification settings couldn't be read. Try iOS settings.",
  iosSoundLimited: "Notification sounds are off in iOS settings.",
  iosDeliveryScope: "Depends on iOS and wake-up push.",
  iosSoundScope: "Notification sounds follow iOS settings.",
  mobileSystemUnavailable: "System notifications aren't available yet. Sounds below play while Yappers is open.",
  mobileDoNotDisturbDescription: "Silences notifications here. Interface sounds and touch feedback stay on.",
  hapticsGroup: "Touch feedback",
  haptics: "Haptic feedback",
  hapticsDescription: "Light feedback for presses, sending and choosing. Follows your device setting.",
  description:
    "Notifications, sounds and Do Not Disturb on this device.",
  desktopGroup: "Desktop notifications",
  desktop: "Show desktop notifications",
  desktopDescription:
    "New messages, mentions and requests while you're elsewhere.",
  showContent: "Show message content",
  showContentDescription:
    "Off: notifications only say there's a new message.",
  soundsGroup: "Sounds",
  sounds: "Play notification sounds",
  soundsDescription:
    "A short sound for messages, mentions, requests and voice joins.",
  volume: "Volume",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Play a test sound",
  uiSoundsGroup: "Interface sounds",
  uiSounds: "Play interface sounds",
  uiSoundsDescription:
    "Short sounds for calls, mutes, reactions and more. Do Not Disturb keeps them.",
  uiVolume: "Interface volume",
  clickSounds: "Play click sounds on buttons",
  clickSoundsDescription: "A soft tap when you press a button. Needs interface sounds.",
  doNotDisturb: "Do Not Disturb",
  doNotDisturbDescription:
    "Silences all notifications here. Interface sounds and unread counts stay.",
  mutesNote:
    "Set a Space's notifications from its menu; mute a channel with its bell.",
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
  conversationGone: "That conversation is no longer available.",
  toast: {
    newMessage: "New message",
    newMention: "New mention",
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} mentioned you: ${text}`,
    friendRequestTitle: "New friend request",
    friendRequestBody: (name: string): string => `${name} wants to be your friend.`,
    friendAcceptedTitle: "Friend request accepted",
    friendAcceptedBody: (name: string): string => `${name} accepted your friend request.`,
    lockedTitle: "Yappers",
    lockedBody: "You have new activity. Unlock Yappers to see it.",
  },
};
