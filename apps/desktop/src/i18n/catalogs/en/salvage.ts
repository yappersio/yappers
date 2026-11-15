// The recovery flow and Settings > Storage's old data (design: data-recovery-mode.md). The
// backend's category labels are English data, never shown; these keys word them. A category's
// note code picks its line here; no host text is shown.
export const salvageMessages = {
  offerTitle: "Recover your old data",
  offerStep: "Your old data is kept aside. Nothing was deleted.",
  offerDetail:
    "Recovery reads the old folder without changing it. The folder stays until you delete it in Settings > Storage.",
  recover: "Recover data",
  notNow: "Not now",
  scanTitle: "Reading your old data",
  scanning: "Reading your old data…",
  scanningDetail: "The old folder is only read. This can take a moment.",
  foundTitle: "What we found",
  foundResult: "Choose what to bring back.",
  importingTitle: "Bringing your data back",
  importingStep: (done: string) => (done === "1" ? "1 category done." : `${done} categories done.`),
  importingHint: "You can keep using Yappers while this runs.",
  importSelected: "Recover selected",
  requiredLabel: "Required",
  stateAvailable: "Available",
  stateRecovered: "Recovered",
  stateNotImported: "Not recovered",
  stateFailed: "Couldn't be recovered",
  stateAnotherVersion: "Written by another version, can't be read",
  stateUnreadable: "Couldn't be read",
  stateNotFound: "Not found in the old data",
  noteAccountAlreadyRestored: "Already on this device",
  noteDatabaseUnreadable: "The old database couldn't be read",
  noteFileIndexUnreadable: "The old file list couldn't be read",
  noteFileStoreMissing: "The old files are missing",
  noteReissuedAfterDeviceChange: "Re-issued automatically",
  stateNeedsAccountKey: "Needs the account key",
  stateNeedsOldDeviceKey: "Needs the old device key",
  stateAfterAccountRestored: "After the account is restored",
  stateRead: (count: string) => `${count} read`,
  stateDamaged: (count: string) => `${count} damaged rows will be skipped`,
  stateSkipped: (count: string) => `${count} skipped`,
  categoryKeys: "Account and device keys",
  categoryProfile: "Profile",
  categoryFriends: "Friends",
  categoryBlocks: "Blocked and ignored people",
  categorySpaces: "Spaces",
  categoryDmHistory: "DM history",
  categoryBackupBuddies: "Backup buddies",
  categoryHeldCopies: "Backups you keep for friends",
  categorySettings: "Settings",
  categorySentFiles: "Files you sent",
  passwordLabel: "Old app password",
  passwordDescription: "The password that protected the old data on this device.",
  rootMissingTitle: "The account key isn't on this device",
  rootMissingDetail:
    "This device has its own key, but the account key was never stored here. Restore the account with your recovery words or pair another device.",
  rootMissingLocal: "Only settings can be recovered until then.",
  rootMissingAccount: "Messages, files and settings can still be recovered.",
  skip: "Skip",
  skipTitle: "Stop recovering?",
  skipDetail:
    "Your old data stays in its folder. You can recover it later from Settings > Storage.",
  skipConfirm: "Stop recovering",
  keepRecovering: "Keep recovering",
  doneTitle: "Recovery finished",
  doneLead: "Your old data is kept in a separate folder until you delete it.",
  openSettings: "Open Settings > Storage",
  summary: (read: string, damaged: string, skipped: string): string => {
    const parts = [read === "1" ? "1 item recovered." : `${read} items recovered.`];
    if (damaged !== "0") {
      parts.push(damaged === "1" ? "1 damaged row skipped." : `${damaged} damaged rows skipped.`);
    }
    if (skipped !== "0") {
      parts.push(skipped === "1" ? "1 item skipped." : `${skipped} items skipped.`);
    }
    return parts.join(" ");
  },
  failedTitle: "Recovery stopped",
  retryRemaining: "Try again",
  stoppedTitle: "Recovery stopped",
  stoppedLead:
    "Your old data is still kept aside. You can recover it later from Settings > Storage.",
  unavailableTitle: "No old data found",
  unavailableLead: "There is no old data folder to recover on this device.",
  failureGeneric: "Recovery couldn't finish. Try again.",
} as const;
