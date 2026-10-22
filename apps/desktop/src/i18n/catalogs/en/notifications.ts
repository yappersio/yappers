// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Notifications",
  title: "Notifications",
  pushLabel: "Wake-up push",
  pushHint: "Lets your phone check for new messages while Yappers is closed. The push carries no message content. Your other devices can wake this one for mentions and replies.",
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
  backgroundConnection: "Stay connected in the background",
  backgroundConnectionDescription: "Messages and calls arrive while Yappers is closed. Uses more battery.",
  batteryOptimized: "Android may stop Yappers in the background to save battery.",
  batteryOptimizedAction: "Allow",
  mobilePermissionLoading: "Checking system notification permission…",
  mobilePermissionAllowed: "System notifications are allowed.",
  mobilePermissionBlocked: "System notifications are blocked. Allow them here or in Android settings.",
  mobileChannelBlocked: "One or more notification channels are blocked in Android settings.",
  mobilePermissionFailed: "System notification settings couldn't be read. Try Android settings.",
  mobilePermissionRequest: "Allow notifications",
  mobileOpenSystemSettings: "Open Android notification settings",
  mobileDeliveryScope: "Background delivery depends on Android and your wake-up push setting. After a force stop, open Yappers again.",
  mobileSoundScope: "System notifications use Android's sound and volume. The app sound preview below is separate; setting its volume to zero also makes system notifications silent.",
  iosOpenSystemSettings: "Open iOS notification settings",
  iosPermissionBlocked: "System notifications are blocked. Allow them here or in iOS settings.",
  iosPermissionFailed: "Notification settings couldn't be read. Try iOS settings.",
  iosSoundLimited: "Notification sounds are off in iOS settings.",
  iosDeliveryScope: "Background delivery depends on iOS and your wake-up push setting.",
  iosSoundScope: "System notification sounds follow iOS settings. The app sound preview is separate.",
  mobileSystemUnavailable: "System notifications are not available in the mobile app yet. The sound preferences below apply while Yappers is open.",
  mobileDoNotDisturbDescription: "Silences notifications and notification sounds on this device. Interface sounds and touch feedback stay on.",
  hapticsGroup: "Touch feedback",
  haptics: "Haptic feedback",
  hapticsDescription: "Light feedback for long presses, sending messages and choosing controls. On by default; respects your device's system setting.",
  description:
    "How Yappers gets your attention on this device: system notifications, sounds and Do Not Disturb. Kept on this device only.",
  desktopGroup: "Desktop notifications",
  desktop: "Show desktop notifications",
  desktopDescription:
    "A system notification for new messages, mentions and friend requests while Yappers is in the background or the conversation is not open.",
  showContent: "Show message content",
  showContentDescription:
    "Off, a notification only says there is a new message and does not show what it says.",
  soundsGroup: "Sounds",
  sounds: "Play notification sounds",
  soundsDescription:
    "A short sound in the style of your current look, for messages, mentions, direct messages, friend requests and people joining or leaving your voice channel.",
  volume: "Volume",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Play a test sound",
  uiSoundsGroup: "Interface sounds",
  uiSounds: "Play interface sounds",
  uiSoundsDescription:
    "A short sound for what you do: joining or leaving a call, muting, reacting, creating and deleting, saving a setting and moving between Spaces. Do Not Disturb leaves them on.",
  uiVolume: "Interface volume",
  clickSounds: "Play click sounds on buttons",
  clickSoundsDescription: "A soft tap when you press a button. Needs interface sounds.",
  doNotDisturb: "Do Not Disturb",
  doNotDisturbDescription:
    "Silences every notification and notification sound on this device. Interface sounds stay on. Unread counts and the badge on the app icon still update.",
  mutesNote:
    "Choose what a Space notifies you of from its menu in your list of Spaces, and mute a channel with the bell in its header. A Space set to Nothing, or a muted channel, makes no notifications or sounds and adds nothing to the badge.",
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
