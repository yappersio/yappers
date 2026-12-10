export const inboxMessages = {
  buddyNotificationBody: "Add them too?",
  unread: "Unread",
  approved: "Approved",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Notifications",
  empty: "No new notifications",
  markAll: "Mark all read",
  markUnread: "Mark unread",
  remove: "Remove notification",
  read: "Mark read",
  today: "Today",
  earlier: "Earlier",
  older: "Older",
  allNotifications: "All notifications",
  accept: "Accept",
  decline: "Decline",
  approve: "Approve",
  call: "Call back",
  videoCall: "Video call back",
  recheck: "Re-check",
  open: "Open",
  now: "Now",
  always: "Always on",
  categories: "Notification categories",
  reactions: "Reactions to my messages",
  voice: "Friends’ voice activity",
  inviteBackground: "Keep Messages on to receive invites while the app is closed.",
  failed: "Could not finish. Try again.",
  storage: "Notifications could not be saved on this device",
  delivery: "Delivery log",
  diagnostics: "Diagnostics",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Friends",
        spaces: "Spaces",
        messages: "Messages",
        calls: "Calls",
        security: "Security",
        backup: "Backups",
        files: "Files",
        app: "App",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Accepted",
        declined: "Declined",
        handled: "Handled elsewhere",
        read: "Read",
        returned: "Called back",
        joined: "Space opened",
        added: "Added",
        verified: "Verified",
        gone: "No longer waiting",
        dismissed: "Not now",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Report received",
  friendRequest: (a: string) => `${a} wants to be friends`,
  friendAccepted: (a: string) => `${a} is now your friend`,
  messageRequest: (a: string) => `${a} sent a message request`,
  joinRequest: (a: string) => `${a} wants to join`,
  joinApproved: "Your join request was approved",
  joinDeclined: "Your join request was declined",
  spaceInvite: (a: string) => `${a} invited you`,
  roleChanged: "Your Space role changed",
  ownershipOffered: (a: string) => (a ? `${a} offered you ownership` : "You were offered ownership"),
  spaceRemoved: "Your Space access ended",
  mention: (a: string, n: number) => (n > 1 ? `${n} new mentions` : `${a} mentioned you`),
  reply: (a: string, n: number) => (n > 1 ? `${n} new replies` : `${a} replied to you`),
  roleMention: (a: string, n: number) =>
    n > 1 ? `${n} new group mentions` : `${a} mentioned your group`,
  directMessage: (a: string, n: number) =>
    n > 1 ? `${a}: ${n} new messages` : `${a} sent a message`,
  channelMessage: (a: string) => `${a} posted in the channel`,
  reaction: (a: string) => (a ? `${a} reacted to your message` : "A new reaction to your message"),
  missedCall: (a: string) => `${a}: missed call`,
  missedVideoCall: (a: string) => `${a}: missed video call`,
  voiceActivity: (a: string) => `${a} is in voice`,
  screenShare: (a: string) => `${a} is sharing their screen`,
  historyRequest: (a: string) => `${a} asks for your chat history`,
  historyRequestedElsewhere: (a: string) => `Chat history with ${a} was requested elsewhere`,
  deviceAdded: "A new device was added to your account",
  deviceRemoved: "A device was removed from your account",
  accountRestored: "Your account was restored on a new device",
  buddyPicked: (a: string) => `${a} made you a trusted friend`,
  backupStale: "Re-check your backup",
  backupFound: "Your account backup was found",
  downloadComplete: "Download finished",
  downloadFailed: "Download failed",
  updateAvailable: "An update is ready",
  deliveryDegraded: "Delivery to offline friends may be delayed",
  oldDataReminder: "Your old data is still on this device",
};
export const backupBuddyMessages = {
  title: "Trusted friend",
  action: (name: string) => `Add ${name} as trusted friend`,
  actionShort: "Add as trusted friend",
  manage: "Trusted friend settings",
  stop: "Remove",
  benefit:
    "You keep each other's encrypted backup; either of you can restore from the other.",
  enable: "Friend backups will also be enabled.",
  stopTitle: "Remove trusted friend",
  stopDescription: "This friend will no longer be a trusted friend.",
  done: "Trusted friend added",
  stopped: "Trusted friend removed",
  alreadyKnown: "That change was already in place.",
  stale: "A newer trust statement is already standing. Refresh and try again.",
  states: {
    none: (name: string) => `${name} is not a trusted friend yet`,
    requested: (name: string) => `${name} asked you to be trusted friends`,
    trusted: (name: string) => `Waiting for ${name} to trust you back`,
    mutual: (name: string) => `${name} will keep your backup; not checked yet`,
    verified: (name: string) => `${name} keeps your backup, verified`,
  },
  addBack: "Add them back",
  tagWaiting: "Waiting for them",
  tag: "Trusted",
  protectedBy: (names: string) => `Protected by ${names}`,
  youProtect: (names: string) => `You protect ${names}`,
  nudge: "Back up with a friend",
  nudgeAction: "Set up",
  notFriend: "Become friends first",
  failed: "Could not update your trusted friend. Try again.",
};
