// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  startupSchemaTitle: "This version can\u2019t open your data",
  startupStoreTitle: "Local data could not be read",
  startupBackendTitle: "Hub\u2019s service is not responding",
  accountRequired: "This device needs recovery",
  accountDetail: "Hub cannot authorize normal account actions from this device\u2019s current state.",
  normalActionsBlocked:
    "Messages, Spaces and device changes stay unavailable until the account reports ready.",
  refresh: "Refresh",
  refreshFailed: "The account state could not be refreshed.",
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
    "Hub recovery words. Keep this file safe and never share it: anyone who has these words can take over your account.",
} as const;
