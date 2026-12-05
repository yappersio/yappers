// Accounts on this device (#156): the switcher in the identity strip, the
// switch status, Settings › Accounts, its rename and remove copy, and the
// routed-wake and startup words the later screens use.

export const accountsMessages = {
  menu: {
    switch: "Switch account",
    add: "Add account",
    manage: "Manage accounts",
  },
  status: {
    switching: (label: string): string => `Switching to ${label}…`,
    preparing: "Getting the account ready…",
    busy: "That account is still closing. Try again in a moment.",
  },
  tip: {
    oneOnline:
      "One account is online at a time. The others collect messages and catch up when you switch back.",
    wait: "Messages wait up to 30 days for an account you are not using.",
  },
  confirm: {
    call: {
      title: "Switch and leave the call?",
      body: "Your call, voice channel or screen share ends first.",
      ok: "Switch",
      cancel: "Stay",
    },
    setup: {
      title: "Switch while setup is running?",
      body: "The setup stops and resumes when you return to this account.",
    },
  },
  rename: {
    label: "Name on this device",
    tip: "Only you see this name.",
    toast: "Name saved",
  },
  row: {
    lastUsed: (time: string): string => `Last used ${time}`,
    attention: "Needs attention",
    setup: "Not set up yet",
    unnamed: "Unnamed account",
    pushWaiting: "New activity",
  },
  remove: {
    title: (label: string): string => `Remove ${label} from this device?`,
    body:
      "Its messages and keys on this device are deleted. To come back you need your recovery words or another device.",
    ok: "Remove",
    inactive: "Switch to this account to remove it.",
    offline: "Couldn't turn off its notifications. Remove anyway?",
    toast: "Account removed",
    oldData: {
      title: (label: string): string => `Also delete the old data kept aside for ${label}?`,
      body:
        "Start fresh kept this account's earlier data aside on this computer. Removing the account deletes that old data and its keys too, and Recover data can no longer read it.",
      ok: "Delete old data too",
    },
  },
  section: "Accounts",
  whileInactive: {
    label: "While not in use",
    off: "Off",
    offHint: "Only push notifications reach it.",
    light: "Notices",
    lightHint: "Messages and calls arrive and notify you.",
    seeder: "Notices and sharing",
    seederHint:
      "Also keeps its Spaces and files available to others. Uses some bandwidth, pauses on battery or metered networks. Shows online if you share your status.",
    lockedHint: "Accounts with an app password only get push notifications.",
    unavailableHint: "Only push notifications reach it for now.",
    linkHint: "People in your Spaces may see that these accounts are on the same device.",
  },
  startup: {
    other: "Use another account",
    remove: "Remove this account from this device",
  },
  onboarding: {
    back: (label: string): string => `Back to ${label}`,
  },
  picker: {
    title: "Choose an account",
    lead: "Pick the account to open. You still get message notifications from the others.",
    add: "Add account",
    start: "Start",
    autoOpen: "Open at start",
    autoOpenFor: (label: string): string => `Open ${label} at start`,
    autoOpenHint: "Opens this account as soon as Yappers starts.",
    empty: "No accounts on this device yet.",
    unread: (count: number): string => `${count} unread`,
    open: (label: string): string => `Start ${label}`,
  },
  duplicate: "This account is already on this device.",
  notice: {
    activity: (label: string): string => `New activity · ${label}`,
    call: (label: string): string => `Call on ${label}`,
    other: "Another account may have new messages",
  },
  deadhandShortcut: "Works while this account is the one in use.",
};
