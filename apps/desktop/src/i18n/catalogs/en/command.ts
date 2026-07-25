import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../../bridge/backend";

export const commandMessages = {
  label: "Command Lens",
  placeholder: "Find places, people, and local activity",
  shortcut: "Ctrl+K",
  closeHint: "Esc closes",
  clearRecents: "Clear recent places",
  empty: (query: string) => `Nothing in your Hub matches “${query}”.`,
  emptyQuery: "Local destinations and recent places",
  groups: {
    actions: "Actions",
    people: "People",
    messages: "Conversations",
    devices: "Devices",
    activity: "Network Activity",
    places: "Places",
    settings: "Settings",
  },
  places: {
    home: ["Home", "Open your backed home", "dashboard"] as const,
    people: ["People", "Open local relationships", "friends", "contacts"] as const,
    messages: ["Messages", "Open Classic Messages", "conversations"] as const,
    devices: ["Devices", "Open devices and authority", "security"] as const,
    activity: ["Network Activity", "Open loaded delivery activity", "delivery"] as const,
    settings: ["Settings", "Open account and device settings", "preferences"] as const,
  },
  settings: {
    general: ["General", "Open general settings", "language"] as const,
    profile: ["Profile", "Open account profile settings", "display name"] as const,
    appearance: ["Appearance & motion", "Open local appearance settings", "theme", "density"] as const,
    privacy: ["Identity & privacy", "Open privacy explanations", "identity"] as const,
    contribution: ["Content contribution", "Open local contribution policy", "storage"] as const,
    desktop: ["Desktop behavior", "Open desktop lifecycle settings", "tray"] as const,
    devices: ["Devices & authority", "Open device settings", "admin"] as const,
    about: ["About & diagnostics", "Open local diagnostics", "schema"] as const,
  },
  actions: {
    addPerson: ["Add a person", "Open Add Person for explicit review", "friend"] as const,
    addPersonCode: [
      "Add using this friend code",
      "Review the code before sending a request",
      "friend",
      "code",
    ] as const,
    resumeBackup: ["Resume backup", "Return to required backup confirmation", "backup"] as const,
    recovery: ["Recovery", "Return to account recovery", "restore"] as const,
  },
  personSubtitle: "Accepted contact",
  conversationSubtitle: "Classic Messages",
  deviceSubtitle: (device: DeviceSnapshot) =>
    `${device.isLocal ? "This device" : "Account device"} · ${device.status}`,
  activitySubtitle: (item: ActivityItemSnapshot) =>
    `${item.direction} · ${item.state} · ${item.contentType}`,
  providerActivityTitle: "Loaded provider activity",
  providerActivitySubtitle: (item: ContentProviderActivitySnapshot) =>
    `${item.direction} · ${item.outcome}`,
  selected: "Selected",
} as const;
