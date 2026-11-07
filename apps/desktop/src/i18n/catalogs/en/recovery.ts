import { commandErrorMessage } from "../../commandErrors";
// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  showWords: "Show recovery words",
  showWordsWarning: "Anyone who sees these words can take your account. Make sure no one is watching and don't take a screenshot.",
  showWordsDone: "Done",
  showWordsWrongPassword: "Wrong password. Try again.",
  showWordsWait: "Wait a moment before trying your password again.",
  showWordsUnavailable: "Recovery words live on your admin devices.",
  showWordsFailed: "Couldn't show recovery words. Try again.",
  startupSchemaTitle: "Unsupported data version",
  startupStoreTitle: "Local data could not be read",
  startupBackendTitle: "Yappers isn\u2019t responding",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "Can\u2019t reach the data folder",
  startupIoDetail:
    "Check disk space and that no program, like antivirus, blocks the folder.",
  startupCorruptTitle: "Your local data is damaged",
  startupCorruptDetail:
    "Try again. If it keeps failing, start fresh and use your recovery words.",
  startupPairingTitle: "Pairing couldn\u2019t resume",
  startupPairingDetail:
    "An unfinished device pairing couldn\u2019t be read. Try again, or save the logs.",
  startupOpenTitle: "Couldn\u2019t open your data",
  startupOpenDetail:
    "Try again. If it keeps failing, start fresh and use your recovery words.",
  freshStart: "Start fresh",
  freshStartTitle: "Move your data aside?",
  freshStartDetail:
    "Your old data is kept aside and Yappers restarts empty.",
  freshStartConfirm: "Move and restart",
  freshStartWord: "start fresh",
  freshStartTypePrompt: (word: string) => `Type ${word} to continue.`,
  freshStartFailed: (code: string): string => commandErrorMessage("en", code, "recovery.freshStartFailed"),
  accountRequired: "This device needs recovery",
  accountDetail: "Your account can\u2019t be used on this device right now.",
  normalActionsBlocked:
    "Messages, Spaces and devices are unavailable until then.",
  refresh: "Refresh",
  refreshFailed: "The account state could not be refreshed.",
  restoreAddBackup: "Add backup file",
  restoreBackupAdded: "Backup added. Finish the import in Settings > Privacy after the restore.",
  restoreBackupFailed: (code: string) => commandErrorMessage("en", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "The newest backup is used. Older files need your OK.",
  restoreBackupNewestKept: "The newest verified backup was kept for this restore.",
  restoreBackupOlderTitle: "Use this older backup file?",
  restoreBackupOlderDetail: "A newer backup exists. This one may miss recent changes.",
  restoreBackupUseOlder: "Use older file",
  restoreBackupKeepNewest: "Keep newest backup",
  restoreBackupDateUnknown: "date unavailable",
  restoreBackupFileDetail: (name: string, date: string) => `${name} — file modified ${date}`,
  restoreBackupWarning: "Not a guarantee. To be safe, export a copy or pair another device.",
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
  startOverFailed: (code: string): string => commandErrorMessage("en", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Mailbox retrying",
  mailboxRecoveryIncomplete: "Mailbox incomplete",
  restoreReason: (reason: string | null): string => commandErrorMessage("en", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Copy",
  wordsCopyLabel: "Copy the recovery words",
  wordsCopied: "Copied",
  wordsSave: "Save",
  wordsSaveLabel: "Save the recovery words to a file",
  wordsCopiedNote:
    "Copied. Cleared from the clipboard in 60 seconds; clipboard history may keep it.",
  wordsCopyFailed: "Couldn't copy the words. Select them and copy them yourself.",
  wordsSaved: (destination: string) => `Saved to ${destination}. Keep the file offline.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("en", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Yappers recovery words. Keep this file safe and never share it: anyone who has these words can take over your account.",
} as const;
