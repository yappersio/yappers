import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  routeTitle: "Settings",
  changeSection: "Change settings section",
  groupAccount: "Account",
  groupExperience: "Experience",
  groupNetwork: "Network",
  groupSystem: "System",
  sectionProfile: "Profile",
  sectionAppearance: "Appearance",
  sectionLanguage: "Language",
  sectionPrivacy: "Privacy",
  sectionContribution: "Content contribution",
  sectionNetwork: "Relays",
  sectionDevices: "Devices & authority",
  sectionAbout: "About & diagnostics",
  sectionVoice: "Voice & audio",
  scopeAccount: "Account",
  scopeDevice: "This device",
  scopeContribution: "Contribution policy",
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
  appearanceTitle: "Appearance",
  appearanceDescription:
    "Pick a look and preview how Hub feels before you keep it. System accessibility settings remain upper bounds.",
  renderingTitle: "Rendering",
  material: "Material",
  materialGlass: "Glass",
  materialTinted: "Tinted",
  materialSolid: "Solid",
  materialDescription:
    "How glass surfaces render. Reduced transparency and forced colours always use Solid.",
  motion: "Motion",
  motionSystem: "System",
  motionFull: "Full",
  motionReduced: "Reduced",
  motionDescription: "How much Hub animates.",
  portals: "Portal transitions",
  portalsFull: "Full",
  portalsQuick: "Quick",
  portalsOff: "Off",
  portalsDescription: "How travel between Spaces plays.",
  playPreview: "Play",
  portalPreviewLabel: "Portal preview",
  ambientEffects: "Ambient effects",
  ambientOn: "On",
  ambientLow: "Low",
  ambientOff: "Off",
  ambientDescription: "Background motion: world drift, clouds, twinkles.",
  density: "Density",
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
  densityDescription: "Spacing of lists and rows.",
  homePlace: "Home place",
  homePlaceDescription: "The place Home shows. Kept on this device only.",
  homePlaceIstanbul: "Istanbul",
  homePlaceTokyo: "Tokyo",
  homePlaceGenerated: (variant: number): string => `Generated scene ${variant}`,
  autoTunedNote: "Chosen for this device's graphics.",
  keepChanges: "Keep changes",
  cancelPreview: "Cancel preview",
  /** The bar that keeps a previewed look (THEME2). */
  previewBarLabel: "Preview",
  previewNote: "You're previewing changes. Keep them, or they're undone when you leave.",
  resetAppearance: "Reset appearance",
  resetAppearanceConfirmTitle: "Reset appearance?",
  resetAppearanceConfirmBody:
    "This returns every appearance setting on this device to its defaults.",
  resetAppearanceConfirmAction: "Reset",
  appearanceSaveError: "Appearance couldn't be saved on this device.",
  notSet: "Not set",
  privacyTitle: "Identity & privacy",
  privacyDescription:
    "Account public key is identity; display names are not globally unique.",
  privacyRootTitle: "Root seed",
  privacyRoot:
    "Root seed governs the account. Normal device operations use device keys.",
  privacyRestoreTitle: "Seed restore",
  privacyRestore:
    "Seed restore preserves identity, not guaranteed history or backup.",
  privacyRelationshipTitle: "Contacts",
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
  devicesTitle: "Devices & authority",
  devicesDescription:
    "Device generations and root-admin availability come from the current account projection.",
  manageDevices: "Manage devices",
  voiceTitle: "Voice & audio",
  voiceDescription:
    "The microphone and speaker Space voice uses, and how you talk. Kept on this device only.",
  voiceKeyboardTitle: "Keyboard",
  aboutTitle: "About & diagnostics",
  aboutDescription:
    "Local projection facts only. These values are not a release or health claim.",
  schemaVersion: "Schema version",
  supportedSchemaVersion: "Supported schema version",
  storeOpen: "Store open",
  contentDegraded: "Content storage degraded",
  coarseNetwork: "Local network service state",
  fontsTitle: "Fonts",
  fontLicensesTrigger: "Third-party font licences (Monda, Fira Code)",
  yes: "Yes",
  no: "No",
  sharingTitle: "Sharing",
  usageTitle: "Usage",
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
