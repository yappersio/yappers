// A Space's word filter and its review queue (test round 1, T34; Discord's AutoMod is the model):
// Space settings > Moderation (the rule editor and the queue of held messages), the note a held message
// wears in the timeline, and what the composer says before a send. The words never promise more than
// the filter keeps: every member's Hub applies the same signed list, but a modified app can still
// read a held message on its own device.

/** "1 word", "12 words". */
function words(count: number): string {
  return count === 1 ? "1 word" : `${count} words`;
}

export const wordFilterMessages = {
  // Space settings > Moderation.
  section: {
    filterTitle: "Word filter",
    filterLead:
      "Mask, hold or block words in this Space.",
    honesty:
      "A modified app can still read held messages.",
    loading: "Loading the word filter",
    loadFailedTitle: "Couldn't load the filter",
    noPermission: "Changing the word filter needs the Moderate messages permission.",

    addLabel: "Add words",
    addPlaceholder: "spam, spam*",
    addHint:
      "Separate with commas. End with * to match prefixes: spam* catches spammer.",
    addAction: "Add",
    actionLabel: "When a message has one",
    actions: {
      mask: "Mask",
      hold: "Hold for review",
      block: "Block",
    },
    actionHints: {
      mask: "Shows *** instead of the word, in every message.",
      hold: "Hides it from everyone but the author and moderators until approved.",
      block: "Holds it, and the sender's app refuses to send it.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Type a word first.";
        case "star":
          return "Only a final * is allowed, as in spam*.";
        case "too_long":
          return "Too long: keep words short.";
        case "control":
          return "Remove line breaks and special characters.";
        case "no_letter":
          return "A word needs at least a letter or a digit.";
        case "duplicate":
          return `"${label}" is already in the list.`;
        case "limit":
          return "The list is full: at most 1,000 words.";
        default:
          return "That word can't be added.";
      }
    },
    added: (count: number): string => `Added ${words(count)}.`,
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name = action === "mask" ? "Masked" : action === "hold" ? "Held for review" : "Blocked";
      return `${name} (${count})`;
    },
    noEntries: "No words yet. Add some above, or switch on a built-in list.",
    removeEntry: (label: string): string => `Remove ${label}`,
    prefixEntry: (label: string): string => `${label}, every word that starts with it`,

    presetsTitle: "Built-in lists",
    presetsLead:
      "Common profanity lists. Their words stay hidden.",
    presetNames: { english: "English list", turkish: "Turkish list" },
    presetOff: "Off",

    holdDaysLabel: "Held messages wait",
    holdDaysUnit: "days",
    holdDaysHint:
      "Unapproved held messages are deleted after this many days.",
    holdDaysRange: "Between 1 and 90 days.",
    holdDaysDecrement: "One day less",
    holdDaysIncrement: "One day more",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} of ${max.toLocaleString("en-US")} words. Each word is at most ${bytes} bytes.`,
    save: "Save word filter",
    revert: "Undo changes",
    saved: "Word filter saved.",
    nothingChanged: "Nothing changed.",
    saveFailed: "Couldn't save the word filter.",
    changedElsewhereTitle: "Filter changed elsewhere",
    changedElsewhere:
      "Another moderator saved changes. Reload to see them; yours will be lost.",
    reload: "Reload",
    saveConfirmTitle: "Save the word filter?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(words(removedWords));
      if (offLists > 0) parts.push(offLists === 1 ? "1 built-in list" : `${offLists} built-in lists`);
      return `${parts.join(" and ")} will stop being filtered for everyone in this Space.`;
    },
    saveOverwriteDetail:
      "Another moderator changed it meanwhile. Saving replaces their changes.",
    saveConfirmAction: "Save",
    saveChanged: "The word filter changed while you were deciding. Nothing was saved.",

    // The queue of held messages.
    queueTitle: "Held messages",
    queueLead:
      "Held messages wait here, visible only to the author and moderators.",
    queueEmpty: "Nothing is waiting for review.",
    queueLoading: "Loading held messages",
    queueFailedTitle: "Couldn't load held messages",
    queueRefresh: "Refresh",
    queueTruncated: "Showing the newest 200.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "a channel you can't see",
    queueMatched: (entries: string): string => `Matched: ${entries}`,
    queueReasons: (reasons: string): string => `Held for: ${reasons}`,
    reasons: {
      link: "links",
      mentions: "mentions",
      repeat: "repeated text",
      rate: "message rate",
    },
    queueNotReadable: "This message can't be read on this device yet.",
    queueCount: (count: number): string => (count === 1 ? "1 message" : `${count} messages`),
    approve: "Approve",
    approveLabel: (author: string): string => `Approve the message from ${author}`,
    deleteHeld: "Delete",
    deleteLabel: (author: string): string => `Delete the message from ${author}`,
    approveGone: "That message no longer waits for review.",
    approveFailed: "Couldn't approve the message.",
    deleteFailed: "Couldn't delete the message.",
    deleteConfirmTitle: "Delete this held message?",
    deleteConfirmDetail:
      "It is deleted for everyone, its author included. This can't be undone.",
    deleteConfirmAction: "Delete message",
    deleteGone: "That message is gone already.",
    approved: "Message approved.",
    deleted: "Message deleted.",
    selectAll: "Select all",
    selectRow: (author: string): string => `Select the message from ${author}`,
    selectedCount: (count: number): string => `${count} selected`,
    approveSelected: "Approve selected",
    deleteSelected: "Delete selected",
    approvedMany: (count: number): string => (count === 1 ? "1 message approved." : `${count} messages approved.`),
    approveManyPartial: (done: number, failed: number): string =>
      `${done} approved, ${failed} couldn't be approved.`,
    deletedMany: (count: number): string => (count === 1 ? "1 message deleted." : `${count} messages deleted.`),
    deleteManyPartial: (done: number, failed: number): string =>
      `${done} deleted, ${failed} couldn't be deleted.`,
    deleteManyConfirmTitle: (count: number): string => `Delete ${count} held messages?`,
    deleteManyConfirmAction: (count: number): string => `Delete ${count} messages`,
    heldNotice: (count: number): string => (count === 1 ? "1 held message" : `${count} held messages`),
    heldNoticeReview: "Review",
    heldMenuEntry: (count: number): string => `Held messages (${count})`,

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      switch (unit) {
        case "days":
          return count === 1 ? "1 day left" : `${count} days left`;
        case "hours":
          return count === 1 ? "1 hour left" : `${count} hours left`;
        case "minutes":
          return count === 1 ? "1 minute left" : `${count} minutes left`;
        case "soon":
          return "Less than a minute left";
        case "expired":
          return "Expired";
      }
    },
  },

  // The note under a held message in the timeline.
  note: {
    waiting: "Waiting for review",
    forAuthor: "Only you and moderators can see it until one approves it.",
    forModerator: "Only its author and moderators can see it until one approves it.",
    matched: (entries: string): string => `Matched: ${entries}`,
    approve: "Approve",
    deleteHeld: "Delete",
  },

  // The composer, before a send.
  composer: {
    blocked: (entries: string): string =>
      `This Space doesn't allow: ${entries}. Change the message to send it.`,
    heldTitle: "Waiting for review",
    held: (entries: string): string =>
      `A moderator has to approve it before others see it. It has: ${entries}.`,
  },
} as const;
