/**
 * Writing a message (test round 1, wave 4, the composer lane): the "Replying to" strip and the Reply
 * actions (T20), the @mention list (T22), pasted and dropped files and a long text sent as a file
 * (X4), and the emoji picker (B4). The Space and direct-message composers share all of it. The
 * refusals of a paste or a drop (`space_attachment_paste_too_large` and the others) are the file
 * errors' own, in `scopedSpaces.errorMessage`.
 */
const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Smileys & emotion", "people-body": "People & body",
  component: "Components", "animals-nature": "Animals & nature", "food-drink": "Food & drink",
  "travel-places": "Travel & places", activities: "Activities", objects: "Objects",
  symbols: "Symbols", flags: "Flags",
};

export const composerMessages = {
  // A reply (T20).
  reply: "Reply",
  replyingTo: (name: string) => `Replying to ${name}`,
  replyingToSelf: "Replying to yourself",
  replyAttachment: "Attachment",
  cancelReply: "Cancel reply",
  replyKeyEscape: "Esc",
  replyHintCancel: "to cancel",
  /** Read out when a reply begins. */
  replyStarted: (name: string) => `Replying to ${name}. Type your answer.`,
  replyStartedToSelf: "Replying to yourself. Type your answer.",
  /** A reply asked for while an edit with unsaved changes is open. */
  replyDropsEditTitle: "Discard your changes?",
  replyDropsEditDescription:
    "Replying closes the edit and drops your changes.",
  replyDropsEditConfirm: "Discard and reply",

  // Discarding a message that failed to send (the last UI step).
  discardSendTitle: "Discard this message?",
  discardSendDetail:
    "It wasn't sent and has no other copy. This can't be undone.",
  discardSendConfirm: "Discard message",
  discardSendFailed: "Could not discard. Try discarding this message again.",
  discardSendPending: "Discarding message…",
  discardSendRetry: "Retry discard",
  discardSendChanged: "That message changed while you were deciding.",

  // Mentions (T22).
  mentionListLabel: "People you can mention",
  channelListLabel: "Channels you can mention",
  mentionOnline: "Online",
  emojiSuggestionLabel: "Emoji suggestions",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) =>
      count === 1 ? "1 saved message can't be read by this version" : `${count} saved messages can't be read by this version`,
    description: "They take up the space new messages are kept in until they send. Discard them to send yours.",
    discard: "Discard them",
    discarded: "Space freed. Send your message again.",
    discardFailed: "They couldn't be discarded. Try again.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Retry or discard the earlier failed message first. Your files and caption are still here.",
  preparingFile: "Preparing file",
  filesBusy: "Another file action is still running. Try again in a moment.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "This file's details can't be removed. Send it as it is?",
    description: (names: string) => `${names} may still show who made it, where it came from and when.`,
    confirmLabel: "Send as it is",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "Add your diagnostics to this chat?",
    description: "The app's report and recent log join the message as one file. Keys and message text are never in it.",
    confirmLabel: "Add file",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "Measure how smoothly the app moves?",
    description: "For about two minutes the app goes through every look and its main pages on its own, then adds a report to this chat. It holds no names or messages.",
    confirmLabel: "Start",
    progressTitle: "Measuring",
    cancel: "Stop",
    cancelled: "Measuring stopped",
    saved: "Report saved",
    failed: "Couldn't finish the measurement",
  },
  filesNotWhileEditing: "Files can't be added while you edit a message.",
  dropTitle: (count: number) =>
    count === 1 ? "Drop the file to add it to your message" : `Drop ${count} files to add them to your message`,
  dropHint: (max: number) => `A message can carry up to ${max} files`,

  // A long text pasted into the composer.
  longTextTitle: "Send this as a file?",
  longTextDescription: (characters: string) =>
    `Your message would be ${characters} characters long.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `That's ${characters} characters, over the ${limit} limit. Send it as a file.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} characters`,
  longTextPreviewLabel: "Start of the text",
  sendAsFile: "Send as message.txt",
  keepAsText: "Keep as text",
  dontPaste: "Don't paste",

  // The emoji picker (B4).
  emojiButton: "Emoji",
  emojiPickerLabel: "Emoji picker",
  emojiSearchLabel: "Search emoji",
  emojiSearchPlaceholder: "Search emoji",
  emojiClearSearch: "Clear the search",
  emojiRecent: "Recently used",
  emojiAll: "All emoji",
  emojiResults: (count: number) => (count === 1 ? "1 emoji" : `${count} emoji`),
  emojiNone: "No emoji match that.",
  emojiLoading: "Loading emoji\u2026",
  emojiLoadFailed: "Emoji couldn't be loaded.",
  emojiRetry: "Retry emoji",
  emojiCategories: "Emoji categories",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Skin tone",
  emojiToneLabels: ["Default tone", "Light skin tone", "Medium-light skin tone", "Medium skin tone",
    "Medium-dark skin tone", "Dark skin tone"] as const,
  emojiVariantsTitle: (name: string) => `Variants of ${name}`,
  emojiBack: "Back to emoji",
  pickEmoji: (name: string) => `Add ${name}`,
} as const;
