export const commonMessages = {
  appName: "Yappers",
  close: "Close",
  back: "Back",
  details: "Details",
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
    pasteFailed: "Couldn't paste. Press Ctrl+V instead.",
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
      text: "When your device can't reach someone directly, a relay server passes the encrypted traffic along. It can't read anything. Anyone can run their own independent relay.",
    },
    spaceRelays: {
      label: "What are Space relay servers?",
      text: "Relay servers this Space suggests to its members. Your own connection settings always come first.",
    },
    mailbox: {
      label: "What is the mailbox?",
      text: "Keeps encrypted messages for you while Yappers is closed and hands them over when you're back. It can't read them. Anyone can run and use their own mailbox server.",
    },
    contribution: {
      label: "What are copies?",
      text: "Your device keeps encrypted copies of Space files you open and passes them on to other members, so files still open when their sender is offline. Direct-message files are never passed on.",
    },
    privateMode: {
      label: "What is private mode?",
      text: "Private mode sends everything through relay servers, so no one sees your IP address. Calls and screen shares may lose quality. Anyone can run their own independent relay.",
    },
    trustedFriend: {
      label: "What is a trusted friend?",
      text: "If you lose access to your devices, you can get back the backups your friend keeps, after signing in with your recovery words. Backups are updated regularly.",
    },
    trustedPending: {
      label: "What is it waiting for?",
      text: (name: string) =>
        `Once ${name} makes you a trusted friend too, you can download your data from your friends if you lose access to your devices.`,
    },
    mirror: {
      label: "What is a mirror?",
      text: "A mirror device keeps the Space's messages and files and serves them to members, so the Space stays available when others are offline.",
    },
    spaceWaker: {
      label: "What does waking sleeping members do?",
      text: "This device watches new activity in the Space and asks each sleeping member's own mailbox for a content-free wake. Their phones fetch and show the notice themselves. Only a Space's owner, an admin or a mirror may do this.",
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
    theme: {
      label: "What is a theme?",
      text: "A theme file recolours one built-in layout. It can change colours and a few structure choices, never layout, behaviour or the app's security surfaces.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    tebibyte: "TB",
    mebibytesPerSecond: "MiB/s",
    day: "days",
  },
  fileFilters: {
    zip: "ZIP archive",
    text: "Text",
    backup: "Yappers account backup",
  },
} as const;
