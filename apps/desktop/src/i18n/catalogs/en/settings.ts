import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Export logs",
  exportLogsDescription: "Recent app logs for troubleshooting.",
  exportLogsAction: "Save ZIP",
  logsExported: "Logs exported.",
  blockedPeople: "Blocked people",
  tabGeneral: "General",
  tabPreviews: "Previews",
  tabLockBackup: "Lock & backup",
  tabLooks: "Looks",
  tabSharing: "Sharing",
  tabData: "Data",
  tabAlerts: "Alerts",
  tabSounds: "Sounds",
  tabServer: "Your server",
  tabLicences: "Licences",
  tabLimits: "Limits",
  pokes: {
    title: "Pokes",
    description: "An easter-egg nudge between friends who are online at the same time.",
    toggle: "Receive pokes",
    toggleDescription:
      "Friends can then nudge you while you are both online. Off by default.",
    selfOffHint: "Turn on to poke friends who have it on too.",
    failedTitle: "Couldn't save.",
    failed: "The choice was not changed. Try again.",
  },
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
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Kept: ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} held by another owner` : "", reasons.mirrored > 0 ? `${reasons.mirrored} in a mirrored Space` : "", reasons.failed > 0 ? `${reasons.failed} could not be removed` : ""].filter((part) => part !== "").join(", ")}.`,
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
  accountBackupDiscardSkipped: "An earlier backup and its messages are still waiting. Finish that import to keep them, or discard the saved copy and import the new file.",
  accountBackupReplaceSkipped: "Discard and import new file",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `Message history is incomplete. Checked ${entries} records, added ${imported} and skipped ${refused}. You can retry the import.`,
  accountBackupDiscardHistory: "Discard pending copy",
  accountBackupDiscardHistoryWarning: "This removes the saved backup and any messages still waiting to be imported. Messages already restored will stay.",
  accountBackupFriendsToggle: "Back up with friends",
  accountBackupFriendsOffTitle: "Stop backing up to friends?",
  accountBackupFriendsOffDescription:
    "Turning off stops backup sharing on this device. Signing a withdrawal deletes the friend’s backup and verification records from this device. Delivery and deletion of remote copies cannot be confirmed.",
  accountBackupWarnings: {
    importUnavailable: "The pending backup import could not be read. You can still change backup settings.",
    more: "Show more friends",
    unsigned: "Some withdrawal requests still need your signature.",
    unconfirmed: "Withdrawals signed. Delivery and deletion of remote copies are unconfirmed.",
    partial: "Partial backup saved. Some records are missing. Keep your previous backup.",
    partialUnconfirmed: "Some records are missing and the save could not be confirmed. Keep your previous backup.",
  },
  accountBackupFriendsOffConfirm: "Turn off",
  accountBackupBuddiesTitle: "Backup buddies",
  accountBackupBuddiesDescription: "Trusted friends keep each other's encrypted backups.",
  accountBackupHeldTotal: (friends: number, size: string) =>
    `You keep backups for ${friends} ${friends === 1 ? "friend" : "friends"} (${size}).`,
  accountBackupWaitingUnlock: "Your account key is locked. Choose “Back up now” and enter your app password if asked.",
  accountBackupFinishPrompt: "A backup is waiting to finish importing.",
  accountBackupNoFriends: "Add friends to choose trusted friends.",
  accountBackupBuddyVerified: (ago: string) => `They protect you, verified ${ago}`,
  accountBackupBuddyVerifiedNow: "They protect you, verified just now",
  accountBackupBuddyMutual: (name: string) => `${name} will keep your backup; not checked yet`,
  accountBackupBuddyWaiting: (name: string) => `Waiting for ${name} to trust you back`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} asked you to be trusted friends`,
  accountBackupBuddyHolding: (size: string) => `You keep their backup (${size})`,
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
  sectionAccounts: "Accounts",
  sectionAppearance: "Appearance",
  sectionLanguage: "Language",
  sectionChat: "Chat",
  sectionPrivacy: "Privacy",
  sectionActivity: "Activity",
  sectionContribution: "File sharing",
  sectionStorage: "Storage",
  sectionNetwork: "Relays",
  sectionDevices: "Devices",
  sectionDiagnostics: "Diagnostics",
  sectionAbout: "About",
  sectionHelp: "Help",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Voice & audio",
  sectionStickers: "Stickers",
  sectionBots: "Bots",
  chatTitle: "Chat",
  languageSectionTitle: "Language",
  languagePickerLabel: "App language",
  languageSystem: (resolved: string): string => `System default (${resolved})`,
  languageNames: {
    en: "English",
    tr: "Turkish",
    de: "German",
    es: "Spanish",
    fr: "French",
    "pt-BR": "Portuguese (Brazil)",
  },
  languageNativeNames: {
    en: "English",
    tr: "Türkçe",
    de: "Deutsch",
    es: "Español",
    fr: "Français",
    "pt-BR": "Português (Brasil)",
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
  appIconMatch: "Match app icon to look",
  appIconMatchDescription: "The home screen icon follows the active look.",
  relayLabels: "Tab labels",

  homePlace: "Home place",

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
  receiptsTitle: "Receipts",
  receiptsDescription: "How your contacts know what you've received and read.",
  readReceipts: "Read receipts",
  readReceiptsDescription:
    "Show when you've read messages. When off, you neither send nor see read receipts.",
  receiptsLoadFailed: "This setting couldn't be loaded.",
  receiptsSaveFailed: "That change wasn't saved. Try again.",

  contributionTitle: "File sharing",
  contributionDescription: "How much of others' files this device keeps and shares.",
  contributionSaved: "Sharing settings saved.",
  contributionRefreshPending: "Settings may have been saved. Showing the latest values.",
  voiceTitle: "Voice & audio",

  voiceKeyboardTitle: "Keyboard",
  aboutTitle: "About & diagnostics",
  quitTitle: "Quit",
  quitHint: "Closing the window keeps Yappers running for messages and calls.",
  quitAction: "Quit Yappers",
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
  stickersCreditTitle: "Stickers",
  stickersCredit: (pack: string, author: string, license: string) => `${pack}: by ${author}, ${license}`,
  soundsCreditTitle: "Interface sounds",
  soundsCredit:
    "Interface sounds are synthesized with an adapted copy of Cuelume, by Daniel Belyi, a curated set of Web Audio interaction sounds (MIT).",
  soundsLicenseTrigger: "Sounds licence (MIT)",
  yes: "Yes",
  no: "No",
  sharingTitle: "Sharing",
  usageTitle: "Usage",
  storageTitle: "Storage",
  storageFile: "Store file",
  storageLastCleanup: "Last cleanup",
  storageResultNever: "Not run yet",
  storageResultStarted: "Interrupted last time",
  storageResultCompacted: (when: string): string => `Compacted ${when}`,
  storageResultTooLarge: "Too large for automatic cleanup",
  storageResultNotWorth: "No cleanup needed",
  storageFreeUp: "Free up space",
  storageFreeUpDetail: "Reclaims unused space when Yappers starts.",
  storageCompactionQueued: "The cleanup runs the next time Yappers starts.",
  storageRequested: "Requested",
  storageRestartNow: "Restart now",
  storageRestartFailed: "Yappers could not restart. Restart it yourself.",
  oldDataTitle: "Old data",
  oldDataDescription:
    "Folders Yappers moved aside stay until you delete them. Deleting one destroys its keys first.",
  oldDataKept: (date: string): string => `Kept aside ${date}`,
  oldDataDatabase: "database",
  oldDataVault: "keys",
  oldDataContains: (parts: readonly string[]): string => `Contains ${parts.join(" and ")}`,
  oldDataContainsNone: "No database or keys inside",
  oldDataFound: "Old data found",
  oldDataRecovered: "Recovered",
  oldDataRecover: "Recover",
  oldDataDelete: "Delete",
  oldDataDeleteTitle: (name: string): string => `Delete ${name}?`,
  oldDataDeleteDescription:
    "This deletes the old data folder permanently. Its keys are destroyed first, and it cannot be undone.",
  oldDataDeletePrompt: (name: string): string => `Type ${name} to delete it.`,
  oldDataDeleteConfirm: "Delete old data",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("en", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Old data deleted.",
  oldDataReminder:
    "Your old data is still kept aside. Delete it when you no longer need it.",
  oldDataLoadFailed: "The old data folders could not be read.",
  reshare: "Resharing",
  pause: "Pause",
  pauseDetail: "Stop serving copies until you resume, transfers under way included",
  resources: "Resources",
  cacheCustom: "Custom size",
  cacheUnit: "Size unit",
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
  storageScreenTitle: "Storage",
  storageScreenDescription: "What this device keeps, and what can be fetched again later.",
  storageUsageTitle: "Usage",
  storageUsageDescription: (total: string): string => `${total} on this device.`,
  storageCacheDisabled: "Automatic caching disabled",
  storageNoLimit: "No automatic limit",
  storageOfLimit: (limit: string): string => `of ${limit} automatic limit`,
  storageByChat: "Usage by chat",
  storagePartial: "Some chats could not be read; these figures are a lower bound.",
  storageKinds: {
    attachments: "Files",
    stickers: "Stickers",
    avatars_covers: "Avatars and covers",
    yapp_state: "Yapp state",
    caches: "Caches",
  },
  storageAllChats: "All chats",
  storageAllKinds: "All kinds",
  storageFilterKind: "File kind",
  storageFilterChat: "Chat",
  storageSort: "Sort",
  storageSortDate: "Newest",
  storageSortSize: "Largest",
  storageSortName: "Name",
  storageSelectAll: "Select every listed file",
  storageSelectFile: (name: string): string => `Select ${name}`,
  storageDelete: "Delete local copies",
  storageDeleteSelected: (count: number): string => `Delete ${count}`,
  storageDeleteTitle: "Delete local copies?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} files (${size}) leave this device. The chats keep their messages and the files can be fetched again.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} files (${size}) include your own upload or a direct-message file the other person may still need. Deleting these last copies cannot be undone from this device.`,
  storageDeleted: (count: number): string => `Deleted ${count} local files.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `Deleted ${removed}; ${failed} stayed.`,
  storageChanged: "The storage list changed. Review it and try again.",
  storageEmpty: "No files match these filters.",
  storageOwnUpload: "Your upload",
  storageLastCopy: "Last copy",
  storageUnshared: "Not shared",
  storageStopSharing: "Stop sharing",
  storageResumeSharing: "Share again",
  storageFilesTitle: "Files",
  storageFilesDescription: (count: number): string =>
    `${count} downloaded files this device can remove or stop sharing.`,
  storageYappsTitle: "Yapps",
  storageYappsDescription:
    "Yapp data this device keeps. Deleting it here never deletes the message, and other members keep their copies.",
  storageYappsEmpty: "No Yapp keeps data on this device.",
  storageYappWhere: {
    dm: (chat: string): string => `Direct message with ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `App room ${chat}`,
  },
  storageYappOpened: (date: string): string => `Last opened ${date}`,
  storageYappNeverOpened: "Not opened on this device",
  storageYappSize: (size: string): string => `About ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `shared state ${state}, local storage ${storage}, app ${app}`,
  storageYappHosted: "You host it",
  storageYappKept: {
    dm: "Shared state is part of your message history. To remove this Yapp and its data from this device, open App info and choose “Remove from this chat”.",
    channel: "You host this Yapp. To stop hosting and remove its shared state, delete the Yapp message in the channel.",
    room: "The room needs this shared state. To start over for everyone, ask a room admin to replace the app.",
  },
  storageYappDelete: "Delete data",
  storageYappDeleteLabel: (name: string): string => `Delete data of ${name}`,
  storageYappDeleteTitle: (name: string): string => `Delete data of ${name}?`,
  storageYappDeleteConfirm: (size: string): string =>
    `About ${size} leaves this device: the Yapp's local storage and its copy of the shared state. The message stays in the chat and other members keep their copies. When you open the Yapp again, its shared state comes back from them.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `About ${size} of this Yapp's local storage leaves this device. ${hosted ? "You host this Yapp, so" : "In this chat"} its shared state stays here. The message stays and other members keep their copies.`,
  storageYappDeleteAll: "Delete all Yapp data",
  storageYappDeleteAllTitle: "Delete all Yapp data on this device?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count === 1 ? "1 Yapp" : `${count} Yapps`}, about ${size}. Messages and protected shared state stay. Local storage on this device is permanently deleted.`,
  storageYappDeleted: (size: string): string => `Yapp data deleted, ${size} freed.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `Deleted ${cleared}; ${failed} stayed.`,
  storageYappAutoTitle: "Automatic cleanup",
  storageYappAuto:
    "A Yapp's local data goes when its message is deleted. After 30 days without opening it here, only the shared state this device can get back from the chat is cleared; the Yapp's own storage stays until you delete it. Yapps you host are kept.",
  storageYappAutoPending: "The first check runs shortly after the app starts.",
  storageYappAutoNone: (date: string): string => `Nothing to clean up. Last check ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `Freed ${size} from ${count} Yapps since the app started. Last check ${date}.`,
  storageLimitTitle: "Automatic cache limit",
  storageLimitDescription:
    "Oldest files from other people are removed first when the limit is reached. Your uploads and DM files stay, and a file you open is fetched again.",
  storageLimit: "Cache limit",
  storageLimitSaved: "Storage limit saved.",
  storagePruneTitle: "Free up space",
  storagePruneDescription: "Remove older local copies, oldest first. Last copies stay.",
  storagePrune: "Remove older copies",
  storagePruneAges: {
    2592000000: {
      label: "Older than 30 days",
      confirm: "Remove local copies older than 30 days in the chosen chat and kind? Messages and files in chats stay.",
    },
    7776000000: {
      label: "Older than 90 days",
      confirm: "Remove local copies older than 90 days in the chosen chat and kind? Messages and files in chats stay.",
    },
    31536000000: {
      label: "Older than a year",
      confirm: "Remove local copies older than a year in the chosen chat and kind? Messages and files in chats stay.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `Removed ${removed} files (${size})${failed > 0 ? `; ${failed} stayed` : ""}.`,
  storagePruneTarget: "Shrink to",
  storagePruneToSize: "Shrink",
  storagePruneTargetDescription: (size: string): string =>
    `Copies you can remove in the chosen chat and kind: ${size}. Shrinking removes the oldest first until they fit.`,
  storagePruneTargetConfirm: (size: string): string =>
    `Remove the oldest local copies in the chosen chat and kind until at most ${size} is left? Last copies, messages and files in chats stay.`,
  error: (code: string): string => commandErrorMessage("en", code, "settings.error"),
} as const;
