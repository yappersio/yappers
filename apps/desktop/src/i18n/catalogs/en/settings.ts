import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  downloadsTitle: "Downloads",
  downloadsDm: "Direct message",
  downloadsRefresh: "Refresh",
  downloadsNext: "Continue",
  downloadsContinueHint: "Continue checking files.",
  downloadsEmpty: "No more files on this device in the conversations checked.",
  downloadsPartial: "Some conversations couldn't be read. The others were checked. Refresh to try again.",
  downloadsSentByYou: "Sent by you",
  downloadsRemove: "Remove",
  downloadsRemoveTitle: "Remove from this device?",
  downloadsConfirm: "Remove this file from this device? Friends and Space members can't download it from you anymore; they can still get it from anyone else who has it.",
  downloadsChanged: "This file or your session changed. Refresh and try again.",
  downloadsRemoved: "File removed from this device.",
  downloadsError: (code: string) => code === "download_held" ? "This file is in use or still needs to be kept on this device. Try again after it is released." :
    code === "download_sent_by_you" ? "Files sent by you are kept on this device." :
    code === "download_changed" ? "This file or your session changed. Refresh and try again." : "The file operation couldn't finish. Refresh and try again.",
  accountBackupImport: "Import backup file",
  accountBackupImporting: "Importing…",
  accountBackupImportConfirmTitle: "Import a backup file?",
  accountBackupImportConfirm: "Friends, Spaces, blocks and your profile are merged in. Newer changes on this account stay. Settings come from the backup.",
  accountBackupImportConfirmLabel: "Choose file",
  accountBackupImported: (contacts: number, spaces: number, blocks: number) => `Backup imported: ${contacts} friends, ${spaces} Spaces, ${blocks} blocks.`,
  accountBackupImportLeft: "Some records appear once your friends or devices sync.",
  accountBackupImportOlder: "This copy is older than your newest backup, so your settings were kept.",
  accountBackupImportRestart: "Restart to apply settings",
  accountBackupImportFailed: (code: string) => commandErrorMessage("en", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "A backup import is waiting to finish.",
  accountBackupFinishImport: "Finish import",
  accountBackupFriendsToggle: "Protect my trusted friends: keep and send backups",
  accountBackupFriendsOffTitle: "Stop backing up to friends?",
  accountBackupFriendsOffDescription: "Your backup buddies stop keeping your backup, and you stop keeping theirs.",
  accountBackupFriendsOffConfirm: "Turn off",
  accountBackupBuddiesTitle: "Backup buddies",
  accountBackupBuddiesDescription: "Friends who trust each other keep an encrypted copy of each other's backup.",
  accountBackupHeldTotal: (friends: number, size: string) => `You keep backups for ${friends} ${friends === 1 ? "friend" : "friends"} (${size}).`,
  accountBackupWaitingUnlock: "Backup waiting for unlock.",
  accountBackupFinishPrompt: "Your backup file is ready to import.",
  accountBackupNoFriends: "Add friends to choose backup buddies.",
  accountBackupBuddyVerified: (ago: string) => `Holds your backup, verified ${ago}`,
  accountBackupBuddyVerifiedNow: "Holds your backup, verified just now",
  accountBackupBuddyMutual: "Trusts you back; not checked yet",
  accountBackupBuddyWaiting: "Waiting for them to trust you back",
  accountBackupBuddyTrustsYou: "Trusts you",
  accountBackupBuddyHolding: (size: string) => `You keep their backup (${size})`,
  accountBackupStopTitle: (name: string) => `Stop trusting ${name}?`,
  accountBackupStopDescription: "You stop keeping their backup, and they stop keeping yours.",
  accountBackupStopConfirm: "Stop trusting",
  accountBackupBuddyFailed: (code: string) => commandErrorMessage("en", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Back up to friends now",
  accountBackupBackingUp: "Backing up…",
  accountBackupLast: (when: string) => `Last backup ${when}`,
  accountBackupNone: "No backup for your friends yet.",
  accountBackupJustNow: "just now",
  accountBackupUnverified: "No trusted friend has checked your backup in 14 days.",
  accountBackupTitle: "Account backup",
  accountBackupWarning: "This does not guarantee you'll always be able to reach your data. The best backup is keeping your own copy (export) or syncing your account with another device.",
  accountBackupPassword: "App password",
  accountBackupPasswordTitle: "Enter your app password",
  accountBackupPasswordReason: "Your account key signs the backup, and your app password unlocks it.",
  accountBackupPasswordContinue: "Continue",
  accountBackupRevealPassword: "Show password",
  accountBackupExport: "Export account backup",
  accountBackupSaving: "Exporting…",
  accountBackupSaved: (destination: string) => `Account backup saved to ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) => `Backup written to ${destination}; disk durability could not be confirmed.`,
  accountBackupFailed: (code: string) => commandErrorMessage("en", code, "settings.accountBackupFailed"),

  routeTitle: "Settings",
  mobileMediaTitle: "Media downloads",
  mobileCellularMedia: "Download videos and files on cellular data",
  mobileCellularMediaDetail: "Photos always download. Videos and other files wait for Wi-Fi; tap one to download it on any connection.",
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
  sectionContribution: "Content contribution",
  sectionNetwork: "Relays",
  sectionDevices: "Devices",
  sectionAbout: "About & diagnostics",
  sectionVoice: "Voice & audio",
  scopeAccount: "Account",
  scopeDevice: "This device",
  languageSectionTitle: "Language & region",
  languagePickerLabel: "Choose the interface language",
  languageSystem: (resolved: string): string => `System default (${resolved})`,
  languageAppliesImmediately: "Applies immediately, on this device only.",
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profile",
  profileDescription: "Your profile as friends see it.",
  profileBanner: "Banner",
  profileSaved: "Profile saved on this device.",
  profileSavedOffline: "Shared when you're back online.",
  profileRefreshPending:
    "Profile update may have committed. Current account state was refreshed.",
  profileRefreshFailed:
    "Profile update may have committed, but current account state could not be refreshed.",
  profileStale:
    "Profile changed while this draft was open. Reset the draft before saving.",
  resetDraft: "Reset draft",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Unsaved changes",
  discardChanges: "Discard",
  statusNotPresence: "Shown to friends, not your online status.",
  appearanceTitle: "Appearance",
  appearanceDescription:
    "System accessibility settings take priority.",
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
  ambientDescription: "Background motion: world drift, clouds, twinkles.",
  density: "Density",
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
  densityDescription: "Spacing of lists and rows.",
  homePlace: "Home place",
  homePlaceDescription: "The place Home shows. Kept on this device only.",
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
  privacyDescription:
    "Account public key is identity; display names are not globally unique.",
  privacyRootTitle: "Recovery words",
  privacyRoot:
    "Your recovery words control the account. Day to day, each device signs with its own keys.",
  privacyRestoreTitle: "Restoring from words",
  privacyRestore: "Your recovery words bring back your account, not necessarily its history.",
  privacyRelationshipTitle: "Contacts",
  privacyRelationship:
    "Only people you accept see your About and status. Others see just your name.",
  privacyAddressTitle: "Your IP address",
  privacyAddress:
    "In Standard, people you connect to directly can see your IP address. In Private, only the relay sees it. Link previews contact websites directly when you enable them.",
  contributionTitle: "Content contribution",
  contributionDescription:
    "What this device keeps of other members' files, and how it passes them on.",
  contributionBoundary:
    "Resharing serves the copies you downloaded of other members' Space files to members who ask for them, so a file stays reachable while its sender is offline. Your own uploads are always kept, and served while you are online, whatever these settings say. Files you received in direct messages are never reshared, but count as copies. Copies stay encrypted. A value of 0 means never.",
  contributionSaved: "Contribution policy saved.",
  contributionRefreshPending:
    "Policy may have committed. Current policy was fetched again before editing continues.",
  devicesTitle: "Devices",
  devicesDescription:
    "The devices signed in to your account, and whether this one can manage them.",
  manageDevices: "Manage devices",
  voiceTitle: "Voice & audio",
  voiceDescription:
    "The microphone and speaker Space voice uses, and how you talk. Kept on this device only.",
  voiceKeyboardTitle: "Keyboard",
  aboutTitle: "About & diagnostics",
  windowsStartupTitle: "Startup",
  startWithWindows: "Start with Windows",
  startWithWindowsDescription: "Start Yappers when you sign in to Windows, on this device only.",
  windowsStartupFailed: "Windows startup could not be read or changed. Try again.",
  schemaVersion: "Data format version",
  supportedSchemaVersion: "Newest data format this app reads",
  storeOpen: "Local data open",
  contentDegraded: "File storage has problems",
  coarseNetwork: "Network",
  fontsTitle: "Fonts",
  fontLicensesTrigger: "Third-party font licences (Monda, Fira Code)",
  iconsTitle: "Icons",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Icons by ${authors} from ${site} (${license})`,
  iconLicenseTrigger: "Icon licence (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit: "Twemoji artwork by Twitter and contributors, maintained by jdecked/twemoji, under Creative Commons Attribution 4.0 (CC BY 4.0). Source: github.com/jdecked/twemoji. Licence: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit: "Emoji data by Emojibase (MIT), with Unicode CLDR annotations under the Unicode License v3. Artwork and data are bundled locally.",
  emojiLicenseTrigger: "Emoji sources and licences",
  noiseCreditTitle: "Noise suppression",
  noiseCredit:
    "AI noise suppression uses RNNoise, by Jean-Marc Valin, Mozilla and the Xiph.Org Foundation, through the nnnoiseless library by Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "Noise suppression licence (BSD-3-Clause)",
  soundsCreditTitle: "Interface sounds",
  soundsCredit:
    "Interface sounds are synthesized with an adapted copy of Cuelume, by Daniel Belyi, a curated set of Web Audio interaction sounds (MIT).",
  soundsLicenseTrigger: "Interface sounds licence (MIT)",
  yes: "Yes",
  no: "No",
  sharingTitle: "Sharing",
  usageTitle: "Usage",
  reshare: "Resharing",
  pause: "Pause",
  pauseDetail: "Stop serving copies until you resume, transfers under way included",
  resources: "Resources",
  diskLimit: "Disk limit",
  diskLimitDetail:
    "Space for copies of others' files; the least recently used go first. 0: keep none.",
  contentLimit: "Content limit",
  contentLimitDetail: "How many copies to keep. 0: keep none.",
  concurrentTransfers: "Concurrent transfers",
  concurrentTransfersDetail: "Copies served at once. 0: never serve copies.",
  uploadRate: "Upload rate",
  uploadRateDetail: "Upload speed for copies. 0: never upload copies.",
  retention: "Retention",
  retentionDetail: "Let go of a copy unused this long. 0: never by age.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "Let go of some copies?",
  contributionStale: "These settings changed. Review the refreshed values and save again.",
  releaseCopiesEstimate: (count: number, bytes: string) => `These settings are estimated to release ${count} copies (${bytes}). New copies or recent use can change this estimate; disk space may be reclaimed later. Your uploads and DM files stay. Fetching a released file again needs someone who holds it online.`,
  releaseCopiesConfirm: "Save and let go",
  releaseCopiesChanged: "These settings changed while you were deciding.",
  conditions: "Conditions",
  network: "Network",
  battery: "Battery",
  diskUsage: "Copies of others' files",
  content: "Copies",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} of ${limit}`,
  ownUsage: "Your uploads and DM files",
  /** `size` is a formatted byte size. */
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
