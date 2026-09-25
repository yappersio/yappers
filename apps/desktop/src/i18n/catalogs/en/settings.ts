import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  routeTitle: "Settings",
  changeSection: "Change settings section",
  groupAccount: "Account",
  groupExperience: "Experience",
  groupSystem: "System",
  sectionGeneral: "General",
  sectionProfile: "Profile",
  sectionAppearance: "Appearance & motion",
  sectionPrivacy: "Identity & privacy",
  sectionContribution: "Content contribution",
  sectionDesktop: "Desktop behavior",
  sectionDevices: "Devices & authority",
  sectionAbout: "About & diagnostics",
  sectionVoice: "Voice & audio",
  scopeAccount: "Account",
  scopeDevice: "This device",
  scopeContribution: "Contribution policy",
  generalTitle: "General",
  generalDescription: "Current product capabilities and local defaults.",
  languageTitle: "Language",
  languageSectionTitle: "Language & region",
  languageDescription:
    "Language and regional formatting used by this device.",
  languagePickerLabel: "Choose the interface language",
  languageSystem: (resolved: string): string => `System default (${resolved})`,
  languageAppliesImmediately: "Applies immediately, on this device only.",
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profile",
  profileDescription:
    "Signed account details shown according to the relationship privacy boundary.",
  profileSaved:
    "Profile saved locally. This does not prove remote peers have observed it.",
  profileRefreshPending:
    "Profile update may have committed. Current account state was refreshed.",
  profileRefreshFailed:
    "Profile update may have committed, but current account state could not be refreshed.",
  profileStale:
    "Profile changed while this draft was open. Reset the draft before saving.",
  resetDraft: "Reset draft",
  statusNotPresence:
    "Status is profile text shared with accepted contacts. It is not live presence.",
  appearanceTitle: "Appearance & motion",
  appearanceDescription:
    "Preview local presentation preferences. System accessibility settings remain upper bounds.",
  theme: "Theme",
  themeSystem: "System",
  themeLight: "Light",
  themeDark: "Dark",
  material: "Material",
  materialClear: "Clear",
  materialSoftGlass: "Soft glass",
  materialReduced: "Reduced transparency",
  motion: "Motion",
  motionSystem: "System",
  motionFull: "Full",
  motionReduced: "Reduced",
  ambientEffects: "Ambient effects",
  ambientOn: "On",
  ambientLow: "Low",
  ambientOff: "Off",
  density: "Density",
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
  backgroundPreset: "App background",
  backgroundNone: "None",
  backgroundMist: "Mist",
  backgroundDepth: "Depth",
  previewActive: "Preview active",
  previewSurface: "Appearance preview",
  previewMessage: "A representative message surface",
  keepChanges: "Keep changes",
  cancelPreview: "Cancel preview",
  resetPreferences: "Reset preferences",
  preferenceError: "Local preferences could not be saved.",
  previewControl: "Hub control",
  notSet: "Not set",
  privacyTitle: "Identity & privacy",
  privacyDescription:
    "Account public key is identity; display names are not globally unique.",
  privacyRoot:
    "Root seed governs the account. Normal device operations use device keys.",
  privacyRestore:
    "Seed restore preserves identity, not guaranteed history or backup.",
  privacyRelationship:
    "About and status are accepted-contact data. Pre-acceptance identity stays bounded.",
  contributionTitle: "Content contribution",
  contributionDescription:
    "Local limits for storing and serving verified encrypted content.",
  contributionBoundary:
    "Hub may store and serve verified encrypted content within these limits. These controls do not reveal plaintext and do not select, send, download, or pin files.",
  contributionSaved: "Contribution policy saved.",
  contributionRefreshPending:
    "Policy may have committed. Current policy was fetched again before editing continues.",
  desktopTitle: "Desktop behavior",
  desktopDescription:
    "Closing the main window hides Hub to the tray. Only tray Quit fully exits.",
  desktopUnavailable:
    "Run-at-startup is not shown because no read/write desktop capability is projected.",
  devicesTitle: "Devices & authority",
  devicesDescription:
    "Device generations and root-admin availability come from the current account projection.",
  manageDevices: "Manage devices",
  voiceTitle: "Voice & audio",
  voiceDescription:
    "The microphone and speaker Space voice uses, and how you talk. Kept on this device only.",
  aboutTitle: "About & diagnostics",
  aboutDescription:
    "Local projection facts only. These values are not a release or health claim.",
  schemaVersion: "Schema version",
  supportedSchemaVersion: "Supported schema version",
  storeOpen: "Store open",
  contentDegraded: "Content storage degraded",
  coarseNetwork: "Local network service state",
  yes: "Yes",
  no: "No",
  help: "About content sharing",
  title: "Content sharing",
  subtitle: "Local resource policy",
  closeSettings: "Close settings",
  reshare: "Resharing",
  pause: "Pause",
  pauseDetail: "Hold new transfers",
  resources: "Resources",
  diskLimit: "Disk limit",
  contentLimit: "Content limit",
  concurrentTransfers: "Concurrent transfers",
  uploadRate: "Upload rate",
  retention: "Retention",
  conditions: "Conditions",
  network: "Network",
  battery: "Battery",
  diskUsage: "Disk usage",
  content: "Content",
  requireAllowed: "Only when allowed",
  allowUnknown: "Allow when unknown",
  allowConstrained: "Allow when constrained",
  signal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Allowed";
      case "constrained":
        return "Constrained";
      case "unknown":
        return "Unknown";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Contribution allowed";
      case "disabled":
        return "Contribution disabled";
      case "paused":
        return "Contribution paused";
      case "bandwidth_limit":
        return "Bandwidth limit reached";
      case "network_constrained":
        return "Waiting for network conditions";
      case "battery_constrained":
        return "Waiting for battery conditions";
      case "disk_limit":
        return "Disk limit reached";
      case "content_count_limit":
        return "Content limit reached";
      case "serve_concurrency_limit":
        return "Transfer limit reached";
    }
  },
  error: (code: string): string => {
    if (code === "content_resource_policy_refresh_pending") {
      return "Settings were saved, but current status could not be read.";
    }
    return code === "content_resource_policy_failed"
      ? "Resource policy could not be saved."
      : "Content settings could not be loaded.";
  },
} as const;
