import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Export logs",
  exportLogsDescription: "Recent app logs for troubleshooting.",
  exportLogsAction: "Save ZIP",
  logsExported: "Logs exported.",
  blockedPeople: "Blocked people",
  downloadsTitle: "Downloads",
  downloadsDm: "Direct message",
  downloadsRefresh: "Refresh",
  downloadsEmpty: "No files on this device yet.",
  downloadsPartial: "Some conversations couldn't be read. Refresh to try again.",
  downloadsSentByYou: "Sent by you",
  downloadsRemove: "Remove",
  downloadsRemoveTitle: "Remove from this device?",
  downloadsConfirm: "Others can no longer download it from you.",
  downloadsChanged: "This file or your session changed. Refresh and try again.",
  downloadsRemoved: "File removed from this device.",
  downloadsRemoveAll: "Remove all",
  downloadsRemoveAllTitle: "Remove all files from this device?",
  downloadsRemoveAllConfirm: "Files you sent stay. Others can no longer download the rest from you.",
  downloadsRemovedAll: (removed: number, kept: number): string =>
    kept > 0 ? `${removed} removed, ${kept} in use stay.` : `${removed} removed.`,
  cacheTitle: "Cache",
  cacheEmpty: "Nothing to clear.",
  cacheClear: "Clear cache",
  cacheConfirmTitle: "Clear the cache?",
  cacheConfirm: (size: string): string =>
    `Removes ${size} of other people's Space files from this device. Direct message files and your own uploads stay.`,
  cacheCleared: (size: string, kept: number): string =>
    kept > 0 ? `${size} freed, ${kept} in use stay.` : `${size} freed.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "This file is in use right now. Try again later."
      : code === "download_sent_by_you"
        ? "Files sent by you are kept on this device."
        : code === "download_changed"
          ? "This file or your session changed. Refresh and try again."
          : "The file operation couldn't finish. Refresh and try again.",
  accountBackupImport: "Import backup",
  accountBackupImporting: "Importing…",
  accountBackupImportConfirmTitle: "Import a backup file?",
  accountBackupImportConfirm:
    "Merges friends, Spaces, blocks and profile. Settings come from the backup.",
  accountBackupImportConfirmLabel: "Choose file",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) =>
    `Backup imported: ${contacts} friends restored, ${waiting} waiting for friends, ${failed} not verified; ${spaces} Spaces, ${blocks} blocks.`,
  accountBackupImportLeft: "Some items appear once your friends or devices sync.",
  accountBackupImportOlder:
    "This copy is older than your newest backup, so your settings were kept.",
  accountBackupSettingsSkipped: "Some settings did not apply. Set them again in Settings.",
  accountBackupImportRestart: "Restart to apply",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "A backup import is waiting to finish.",
  accountBackupFinishImport: "Finish import",
  accountBackupFriendsToggle: "Back up with friends",
  accountBackupFriendsOffTitle: "Stop backing up to friends?",
  accountBackupFriendsOffDescription:
    "Your trusted friends stop keeping your backup, and you stop keeping theirs.",
  accountBackupFriendsOffConfirm: "Turn off",
  accountBackupBuddiesTitle: "Backup buddies",
  accountBackupBuddiesDescription: "Trusted friends keep each other's encrypted backups.",
  accountBackupHeldTotal: (friends: number, size: string) =>
    `You keep backups for ${friends} ${friends === 1 ? "friend" : "friends"} (${size}).`,
  accountBackupWaitingUnlock: "Backup waiting for unlock.",
  accountBackupFinishPrompt: "Your backup file is ready to import.",
  accountBackupNoFriends: "Add friends to choose trusted friends.",
  accountBackupBuddyVerified: (ago: string) => `Holds your backup, verified ${ago}`,
  accountBackupBuddyVerifiedNow: "Holds your backup, verified just now",
  accountBackupBuddyMutual: "Trusts you back; not checked yet",
  accountBackupBuddyWaiting: "Waiting for them to trust you back",
  accountBackupBuddyTrustsYou: "Trusts you",
  accountBackupBuddyHolding: (size: string) => `You keep their backup (${size})`,
  accountBackupStopTitle: (name: string) => `Stop trusting ${name}?`,
  accountBackupStopDescription: "You stop keeping their backup, and they stop keeping yours.",
  accountBackupStopConfirm: "Stop trusting",
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Back up now",
  accountBackupBackingUp: "Backing up…",
  accountBackupLast: (when: string) => `Last backup ${when}`,
  accountBackupNone: "No backup for your friends yet.",
  accountBackupJustNow: "just now",
  accountBackupUnverified: "No trusted friend has checked your backup in 14 days.",
  accountBackupTitle: "Account backup",
  accountBackupWarning: "Not a guarantee. To be safe, export a copy or pair another device.",
  accountBackupPassword: "App password",
  accountBackupPasswordTitle: "App password",
  accountBackupPasswordReason: "To protect your account backup.",
  accountBackupPasswordContinue: "Continue",
  accountBackupRevealPassword: "Show password",
  accountBackupExport: "Export backup",
  accountBackupSaving: "Exporting…",
  accountBackupSaved: (destination: string) => `Account backup saved to ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Backup saved to ${destination}, but the save couldn't be confirmed.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("en", code, "settings.accountBackupFailed"),

  routeTitle: "Settings",
  autoDownloadTitle: "Automatic downloads",
  autoDownloadPhotos: "Photos",
  autoDownloadEveryone: "From everyone",
  autoDownloadTrusted: "Friends and my Spaces",
  autoDownloadWifi: "Only on Wi-Fi",
  autoDownloadNever: "Never",
  autoDownloadOtherFiles: "Videos and files",
  autoDownloadOnTap: "When you tap",
  mobileDataStorage: "Data & storage",
  changeSection: "Change settings section",
  groupAccount: "Account",
  groupExperience: "Experience",
  groupNetwork: "Network",
  groupSystem: "System",
  sectionProfile: "Profile",
  sectionAppearance: "Appearance",
  sectionLanguage: "Language",
  sectionPrivacy: "Privacy",
  sectionContribution: "File sharing",
  sectionNetwork: "Relays",
  sectionDevices: "Devices",
  sectionDiagnostics: "Diagnostics",
  sectionAbout: "About",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Voice & audio",
  languageSectionTitle: "Language",
  languagePickerLabel: "App language",
  languageSystem: (resolved: string): string => `System default (${resolved})`,
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profile",

  profileAccountId: "Your account ID",
  profileAccountIdCopy: "Copy account ID",
  profileAccountIdCopied: "Account ID copied",
  profileAccountIdCopyFailed: "Couldn't copy. Select the ID and copy it.",
  profileBanner: "Banner",
  profileSaved: "Profile saved on this device.",
  profileSavedOffline: "Shared when you're back online.",
  profileRefreshPending: "Your profile may have been saved. Showing the latest version.",
  profileRefreshFailed: "Your profile may have been saved, but it couldn't be refreshed.",
  profileStale: "Profile changed while this draft was open. Reset the draft before saving.",
  resetDraft: "Reset draft",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Unsaved changes",
  discardChanges: "Discard",
  statusNotPresence: "Shown to friends, not your online status.",
  appearanceTitle: "Appearance",
  renderingTitle: "Rendering",
  material: "Material",
  materialGlass: "Glass",
  materialTinted: "Tinted",
  materialSolid: "Solid",

  motion: "Motion",
  motionSystem: "System",
  motionFull: "Full",
  motionReduced: "Reduced",
  portals: "Portal transitions",
  portalsFull: "Full",
  portalsQuick: "Quick",
  portalsOff: "Off",
  playPreview: "Play",
  portalPreviewLabel: "Portal preview",
  ambientEffects: "Ambient effects",
  ambientOn: "On",
  ambientLow: "Low",
  ambientOff: "Off",

  density: "Density",
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
  relayLabels: "Tab labels",

  homePlace: "Home place",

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
  privacyTitle: "Identity & privacy",

  privacyRootTitle: "Recovery words",
  privacyRoot: "Your recovery words control your account.",
  privacyRestoreTitle: "Restoring from words",
  privacyRestore: "Your recovery words bring back your account, not necessarily its history.",
  privacyRelationshipTitle: "Contacts",
  privacyRelationship:
    "Only people you accept see your About and status. Others see just your name.",
  privacyAddressTitle: "Your IP address",
  privacyAddress: "Standard: faster, your contacts can see your IP. Private: always via relay.",
  contributionTitle: "File sharing",
  contributionDescription: "How much of others' files this device keeps and shares.",
  contributionBoundary: "Keeps Space files available. DM files are never reshared. 0: never.",
  contributionSaved: "Sharing settings saved.",
  contributionRefreshPending: "Settings may have been saved. Showing the latest values.",
  voiceTitle: "Voice & audio",

  voiceKeyboardTitle: "Keyboard",
  aboutTitle: "About & diagnostics",
  windowsStartupTitle: "Startup",
  startWithWindows: "Start with Windows",
  windowsStartupFailed: "Windows startup could not be read or changed. Try again.",
  schemaVersion: "Data format version",
  supportedSchemaVersion: "Newest supported format",
  storeOpen: "Local data open",
  contentDegraded: "File storage has problems",
  coarseNetwork: "Network",
  fontsTitle: "Fonts",
  fontLicensesTrigger: "Font licences (OFL)",
  iconsTitle: "Icons",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Icons by ${authors} from ${site} (${license})`,
  iconLicenseTrigger: "Icon licence (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit:
    "Twemoji artwork by Twitter and contributors, maintained by jdecked/twemoji, under Creative Commons Attribution 4.0 (CC BY 4.0). Source: github.com/jdecked/twemoji. Licence: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Emoji data by Emojibase (MIT), with Unicode CLDR annotations under the Unicode License v3. Artwork and data are bundled locally.",
  emojiLicenseTrigger: "Emoji sources and licences",
  noiseCreditTitle: "Noise suppression",
  noiseCredit:
    "AI noise suppression uses RNNoise, by Jean-Marc Valin, Mozilla and the Xiph.Org Foundation, through the nnnoiseless library by Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "RNNoise licence",
  soundsCreditTitle: "Interface sounds",
  soundsCredit:
    "Interface sounds are synthesized with an adapted copy of Cuelume, by Daniel Belyi, a curated set of Web Audio interaction sounds (MIT).",
  soundsLicenseTrigger: "Sounds licence (MIT)",
  yes: "Yes",
  no: "No",
  sharingTitle: "Sharing",
  usageTitle: "Usage",
  reshare: "Resharing",
  pause: "Pause",
  pauseDetail: "Stop serving copies until you resume, transfers under way included",
  resources: "Resources",
  cacheSize: "Cache size",
  /** `used` is the formatted size the copies take now. */
  cacheSizeDetail: (used: string): string =>
    `Others' Space files you opened; least used go first. Chat files are kept separately. ${used} used.`,
  cacheSizeNone: "None",
  cacheSizeUnlimited: "Unlimited",
  contentLimit: "Content limit",
  contentLimitDetail: "How many copies to keep. 0: keep none.",
  concurrentTransfers: "Concurrent transfers",
  concurrentTransfersDetail: "Copies served at once. 0: never serve copies.",
  uploadRate: "Upload rate",
  uploadRateDetail: "Upload speed for copies. 0: never upload copies.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "Let go of some copies?",
  contributionStale: "These settings changed. Review the refreshed values and save again.",
  releaseCopiesEstimate: (count: number, bytes: string) =>
    `About ${count} copies (${bytes}) will be removed. Your uploads and received chat files stay; re-downloading needs someone online.`,
  releaseCopiesConfirm: "Save and let go",
  releaseCopiesChanged: "These settings changed while you were deciding.",
  conditions: "Conditions",
  network: "Network",
  battery: "Battery",
  content: "Copies",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} of ${limit}`,
  ownUsage: "Your files",
  /** `size` is a formatted byte size. */
  receivedUsage: "Received in chats",
  ownUsageValue: (size: string, count: number): string =>
    count === 1 ? `${size} in 1 file` : `${size} in ${count} files`,
  networkRequireAllowed: "Only on an unmetered network",
  networkAllowUnknown: "Pause on a metered network",
  networkAllowConstrained: "Also on a metered network",
  batteryRequireAllowed: "Only on mains power",
  batteryAllowUnknown: "Pause on battery",
  batteryAllowConstrained: "Also on battery",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Now: not metered";
      case "constrained":
        return "Now: metered";
      case "unknown":
        return "Now: not known on this device";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Now: on mains power";
      case "constrained":
        return "Now: on battery";
      case "unknown":
        return "Now: not known on this device";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "On: copies are served to members who ask";
      case "disabled":
        return "Off: only your own uploads are served";
      case "paused":
        return "Paused: only your own uploads are served";
      case "bandwidth_limit":
        return "Stopped: the upload rate is 0";
      case "network_constrained":
        return "Waiting: this network is metered";
      case "battery_constrained":
        return "Waiting: this device is on battery";
      case "serve_concurrency_limit":
        return "Stopped: concurrent transfers are 0";
    }
  },
  error: (code: string): string => commandErrorMessage("en", code, "settings.error"),
} as const;
