// Catalog of the notifications (plan slice T5): the Settings section, the mute controls (the
// Space's menu in the switcher, the channel header's bell) and the wording of the system
// notifications themselves. The sounds have no words.

export const notificationsMessages = {
  section: "Notifications",
  title: "Notifications",
  description:
    "How Hub gets your attention on this device: system notifications, sounds and Do Not Disturb. Kept on this device only.",
  desktopGroup: "Desktop notifications",
  desktop: "Show desktop notifications",
  desktopDescription:
    "A system notification for new messages, mentions and friend requests while Hub is in the background or the conversation is not open.",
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
    "Sounds for your actions like joining calls, toggling mute, creating and deleting items, and navigating.",
  uiVolume: "Volume",
  clickSounds: "Play click sounds on buttons",
  clickSoundsDescription:
    "A subtle tap sound when you click any button. Requires interface sounds to be on.",
  doNotDisturbGroup: "Do Not Disturb",
  doNotDisturb: "Do Not Disturb",
  doNotDisturbDescription:
    "Silences every notification and sound on this device. Unread counts and the badge on the app icon still update.",
  mutesNote:
    "Mute a Space from its menu in your list of Spaces, and a channel with the bell in its header. A muted Space or channel makes no notifications or sounds and adds nothing to the badge.",
  muteSpace: "Mute Space",
  unmuteSpace: "Unmute Space",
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
    lockedTitle: "Hub",
    lockedBody: "You have new activity. Unlock Hub to see it.",
  },
};
