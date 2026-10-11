// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  startupSchemaTitle: "This version can\u2019t open your data",
  startupStoreTitle: "Local data could not be read",
  startupBackendTitle: "Yappers\u2019s service is not responding",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "Yappers can\u2019t reach its data folder",
  startupIoDetail:
    "Check that the disk has free space and that no other program, such as antivirus, is blocking the folder.",
  startupCorruptTitle: "Your local data is damaged",
  startupCorruptDetail:
    "Try again. If it keeps failing, start fresh and restore your account with your recovery words.",
  startupPairingTitle: "Device pairing couldn\u2019t resume",
  startupPairingDetail:
    "An unfinished device pairing couldn\u2019t be read. Try again, or save the logs.",
  startupOpenTitle: "Yappers couldn\u2019t open your data",
  startupOpenDetail:
    "Try again. If it keeps failing, start fresh and restore your account with your recovery words.",
  freshStart: "Move data aside and start fresh",
  freshStartTitle: "Move your data aside?",
  freshStartDetail:
    "Yappers keeps the data folder under a new name and restarts empty. Then restore your account with your recovery words, or pair this device again.",
  freshStartConfirm: "Move and restart",
  freshStartWord: "start fresh",
  freshStartTypePrompt: (word: string) => `Type ${word} to continue.`,
  freshStartFailed: (code: string): string => {
    switch (code) {
      case "startup_fresh_start_failed":
        return "The data folder couldn\u2019t be moved. Close programs that use it and try again.";
      default:
        return "Starting fresh isn\u2019t available now.";
    }
  },
  accountRequired: "This device needs recovery",
  accountDetail: "Yappers cannot authorize normal account actions from this device\u2019s current state.",
  normalActionsBlocked:
    "Messages, Spaces and device changes stay unavailable until the account reports ready.",
  refresh: "Refresh",
  refreshFailed: "The account state could not be refreshed.",
  restoreAddBackup: "Add backup file",
  restoreBackupAdded: "Backup file added. Finish the import in Settings, Privacy once the restore is done.",
  restoreBackupFailed: (code: string) => code === "account_import_owner_mismatch" ? "This backup belongs to another account." : code === "account_import_file_changed" ? "The file changed while reading. Choose it again." : code === "account_import_selection_changed" ? "The available backup changed. Keep the newest copy, or choose the older file again to review it." : code === "account_import_conflict" ? "This copy conflicts with a backup of the same version. Your current selection was kept." : "This file could not be added.",
  restoreBackupNewestDefault: "The newest verified backup is selected by default. An older file needs your confirmation.",
  restoreBackupNewestKept: "The newest verified backup was kept for this restore.",
  restoreBackupOlderTitle: "Use this older backup file?",
  restoreBackupOlderDetail: "A newer verified backup is already available. This older copy may omit recent profile, contact or Space changes. Newer known settings will be kept. A newer copy received later is still selected automatically.",
  restoreBackupUseOlder: "Use older file",
  restoreBackupKeepNewest: "Keep newest backup",
  restoreBackupDateUnknown: "date unavailable",
  restoreBackupFileDetail: (name: string, date: string) => `${name} — file modified ${date}`,
  restoreBackupWarning: "This does not guarantee you'll always be able to reach your data. The best backup is keeping your own copy (export) or syncing your account with another device.",
  restoreTitle: "Restoring your account…",
  restoreIncomplete: "Restore incomplete",
  restoreRetrying: "Retrying automatically.",
  restorePaused: "Restore is paused.",
  // Dropping a restore that installed nothing: wrong words, or history nobody answered.
  startOver: "Start over",
  startOverHint: "If the recovery words might be wrong, start over and enter them again.",
  startOverTitle: "Start the restore over?",
  startOverDetail:
    "This device forgets the recovery words you entered. Nothing changes on your account.",
  startOverFailed: (code: string): string => {
    switch (code) {
      case "account_exists":
        return "This restore already set up this device, so it can’t start over.";
      default:
        return "Couldn’t start over. Try again.";
    }
  },
  mailboxRecoveryRetrying: "Mailbox recovery incomplete, retrying",
  mailboxRecoveryIncomplete: "Mailbox recovery incomplete",
  restoreReason: (reason: string | null): string => {
    switch (reason) {
      case "mailbox_unavailable": return "The mailbox cannot be reached.";
      case "history_not_found": return "The account's history has not been found yet.";
      case "unsupported": return "The mailbox does not support account restore yet.";
      case "invalid_history": return "The account's history could not be verified.";
      case "discovery_unavailable": return "Other devices or trusted friends cannot be reached yet.";
      case "activation_failed": return "The restored account could not be activated yet.";
      default: return "The account's history is still being recovered.";
    }
  },
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Copy",
  wordsCopyLabel: "Copy the recovery words",
  wordsCopied: "Copied",
  wordsSave: "Save",
  wordsSaveLabel: "Save the recovery words to a file",
  wordsCopiedNote:
    "Copied. The words leave your clipboard after 60 seconds, if nothing else was copied since. A clipboard history tool may still keep a copy.",
  wordsCopyFailed: "Couldn't copy the words. Select them and copy them yourself.",
  wordsSaved: (destination: string) => `Saved to ${destination}. Keep the file offline.`,
  wordsSaveFailed: (code: string): string => {
    switch (code) {
      case "save_file_busy":
        return "A save window is already open. Finish it, then try again.";
      case "save_file_write_failed":
        return "Couldn't write the file. Pick a place you can save to, such as your Documents folder.";
      case "save_file_unavailable":
        return "Saving a file isn't available here.";
      case "recovery_words_invalid":
        return "These words can't be saved because they aren't a valid recovery phrase.";
      default:
        return "Couldn't save the words. Try again.";
    }
  },
  wordsFileHeader:
    "Yappers recovery words. Keep this file safe and never share it: anyone who has these words can take over your account.",
} as const;
