export const commonMessages = {
  appName: "Yappers",
  close: "Close",
  back: "Back",
  save: "Save",
  cancel: "Cancel",
  retry: "Retry",
  loading: "Loading",
  clear: "Clear",
  notifications: "Notifications",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Resize panel",
  unknownPeer: "Unknown person",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Text editing actions",
    undo: "Undo",
    cut: "Cut",
    copy: "Copy",
    paste: "Paste",
    selectAll: "Select all",
  },
  dialog: {
    discardTitle: "Discard changes?",
    discardDescription: "Your changes aren't saved.",
    discard: "Discard changes",
    keepEditing: "Keep editing",
  },
  confirm: {
    invalidated: "That item no longer exists.",
  },
  windowMenu: {
    label: "Window",
    restore: "Restore",
    minimize: "Minimise",
    maximize: "Maximise",
    close: "Close",
  },
  generation: (value: number) => `Generation ${value}`,
  infoTips: {
    relay: {
      label: "What is a relay server?",
      text: "When your device can't reach someone directly, a relay server passes the encrypted traffic along. It can't read anything.",
    },
    spaceRelays: {
      label: "What are Space relay servers?",
      text: "Relay servers this Space suggests to its members. Your own connection settings always come first.",
    },
    mailbox: {
      label: "What is the mailbox?",
      text: "Keeps encrypted messages for you while Yappers is closed and hands them over when you're back. It can't read them.",
    },
    contribution: {
      label: "What are copies?",
      text: "Your device keeps encrypted copies of Space files you open and passes them on to other members, so files still open when their sender is offline.",
    },
    privateMode: {
      label: "What is private mode?",
      text: "Private mode sends everything through Yappers servers, so no one sees your IP address. Calls and screen shares may lose quality.",
    },
    trustedFriend: {
      label: "What is a trusted friend?",
      text: "A trusted friend keeps an encrypted copy of your account backup, so you can get your account back if you lose your devices. They can't read your messages or the backup.",
    },
    trustedPending: {
      label: "What is it waiting for?",
      text: (name: string) =>
        `Waiting for ${name} to make you a trusted friend too. Then you keep each other's encrypted account backups, so you can get your account back if you lose your devices. Neither of you can read them.`,
    },
    mirror: {
      label: "What is a mirror?",
      text: "A mirror device keeps the Space's messages and files and serves them to members, so the Space stays available when others are offline.",
    },
    cache: {
      label: "What is the cache?",
      text: "Other people's files you opened in Spaces, kept on this device so they open at once next time. Your chats' files are kept apart.",
    },
    devicePairing: {
      label: "What is device pairing?",
      text: "Pairing adds another phone or computer to your account. Your chats and Spaces come along, and you can remove it any time.",
    },
    accountId: {
      label: "What is the account ID?",
      text: "Your account's permanent ID. Share it to add friends, to set up your own servers or when you ask for support. It never changes.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    gibibyteLong: "GiB",
    mebibytesPerSecond: "MiB/s",
    day: "days",
  },
} as const;
