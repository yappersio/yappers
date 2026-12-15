/**
 * Writing a message (test round 1, wave 4, the composer lane): the "Replying to" strip and the Reply
 * actions (T20), the @mention list (T22), pasted and dropped files and a long text sent as a file
 * (X4), and the emoji picker (B4). The Space and direct-message composers share all of it. The
 * refusals of a paste or a drop (`space_attachment_paste_too_large` and the others) are the file
 * errors' own, in `scopedSpaces.errorMessage`.
 */
const EMOJI_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  "smileys-emotion": "Smileys & Emotionen", "people-body": "Personen & Körper",
  component: "Komponenten", "animals-nature": "Tiere & Natur", "food-drink": "Essen & Trinken",
  "travel-places": "Reisen & Orte", activities: "Aktivitäten", objects: "Objekte",
  symbols: "Symbole", flags: "Flaggen",
};

export const composerMessages = {
  // A reply (T20).
  reply: "Antworten",
  replyingTo: (name: string) => `Antwort an ${name}`,
  replyingToSelf: "Antwort an dich selbst",
  replyAttachment: "Anhang",
  cancelReply: "Antwort abbrechen",
  replyKeyEscape: "Esc",
  replyHintCancel: "zum Abbrechen",
  /** Read out when a reply begins. */
  replyStarted: (name: string) => `Antwort an ${name}. Tippe deine Antwort.`,
  replyStartedToSelf: "Antwort an dich selbst. Tippe deine Antwort.",
  /** A reply asked for while an edit with unsaved changes is open. */
  replyDropsEditTitle: "Änderungen verwerfen?",
  replyDropsEditDescription:
    "Antworten schließt die Bearbeitung und verwirft deine Änderungen.",
  replyDropsEditConfirm: "Verwerfen und antworten",

  // Discarding a message that failed to send (the last UI step).
  discardSendTitle: "Diese Nachricht verwerfen?",
  discardSendDetail:
    "Sie wurde nicht gesendet und hat keine andere Kopie. Das kann nicht rückgängig gemacht werden.",
  discardSendConfirm: "Nachricht verwerfen",
  discardSendFailed: "Die Nachricht konnte nicht verworfen werden. Versuche es erneut.",
  discardSendPending: "Nachricht wird verworfen…",
  discardSendRetry: "Verwerfen erneut versuchen",
  discardSendChanged: "Diese Nachricht hat sich geändert, während du überlegt hast.",

  // Mentions (T22).
  mentionListLabel: "Personen, die du erwähnen kannst",
  channelListLabel: "Kanäle, die du erwähnen kannst",
  mentionOnline: "Online",
  emojiSuggestionLabel: "Emoji-Vorschläge",

  // Kept sends this version cannot read, offered for discard when they fill the device's waiting
  // messages (`composer/unreadableSends.ts`).
  unreadableSends: {
    title: (count: number) =>
      count === 1
        ? "1 gespeicherte Nachricht kann von dieser Version nicht gelesen werden"
        : `${count} gespeicherte Nachrichten können von dieser Version nicht gelesen werden`,
    description: "Sie belegen den Platz, in dem neue Nachrichten bis zum Senden aufbewahrt werden. Verwirf sie, um deine zu senden.",
    discard: "Verwerfen",
    discarded: "Platz frei. Sende deine Nachricht erneut.",
    discardFailed: "Sie konnten nicht verworfen werden. Versuche es erneut.",
  },

  // Files that are pasted or dropped (X4, B4).
  attachmentWaiting: "Versuche zuerst, die früher fehlgeschlagene Nachricht erneut zu senden oder zu verwerfen. Deine Dateien und die Bildunterschrift sind noch hier.",
  preparingFile: "Datei wird vorbereitet",
  filesBusy: "Eine andere Dateiaktion läuft noch. Versuche es gleich erneut.",
  // A file whose author, location or dates could not be removed before sending.
  unstrippedAttachments: {
    title: "Die Angaben dieser Datei können nicht entfernt werden. So senden?",
    description: (names: string) => `${names} zeigen möglicherweise noch, wer sie erstellt hat, woher sie stammt und wann.`,
    confirmLabel: "So senden",
  },
  // The hidden "/send-diags" (test 0.0.1 #68): the diagnostics and the log as one file in the tray.
  sendDiagnostics: {
    title: "Deine Diagnose zu diesem Chat hinzufügen?",
    description: "Der Bericht der App und das aktuelle Protokoll kommen als eine Datei zur Nachricht. Schlüssel und Nachrichtentext sind nie enthalten.",
    confirmLabel: "Datei hinzufügen",
  },
  // The hidden "/perf-diags" (test 0.0.1, m6): a timed tour of every look, its report in the tray.
  perfDiagnostics: {
    title: "Messen, wie flüssig sich die App bewegt?",
    description: "Etwa zwei Minuten lang geht die App selbst durch jeden Look und seine Hauptseiten und fügt dann einen Bericht zu diesem Chat hinzu. Er enthält keine Namen oder Nachrichten.",
    confirmLabel: "Starten",
    progressTitle: "Wird gemessen",
    cancel: "Stoppen",
    cancelled: "Messung gestoppt",
    saved: "Bericht gespeichert",
    failed: "Die Messung konnte nicht abgeschlossen werden",
  },
  filesNotWhileEditing: "Dateien können nicht hinzugefügt werden, während du eine Nachricht bearbeitest.",
  dropTitle: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one"
      ? "Zieh die Datei hierher, um sie deiner Nachricht hinzuzufügen"
      : `Zieh ${count} Dateien hierher, um sie deiner Nachricht hinzuzufügen`;
  },
  dropHint: (max: number) => `Eine Nachricht kann bis zu ${max} Dateien enthalten`,

  // A long text pasted into the composer.
  longTextTitle: "Als Datei senden?",
  longTextDescription: (characters: string) =>
    `Deine Nachricht wäre ${characters} Zeichen lang.`,
  longTextDescriptionOverLimit: (characters: string, limit: string) =>
    `Das sind ${characters} Zeichen, über dem Limit von ${limit}. Sende sie als Datei.`,
  /** A message limit as a phrase, for the prompt that says a text is over it. */
  limitCharacters: (count: string) => `${count} Zeichen`,
  longTextPreviewLabel: "Anfang des Textes",
  sendAsFile: "Als message.txt senden",
  keepAsText: "Als Text behalten",
  dontPaste: "Nicht einfügen",

  // The emoji picker (B4).
  emojiButton: "Emoji",
  emojiPickerLabel: "Emoji-Auswahl",
  emojiSearchLabel: "Emoji suchen",
  emojiSearchPlaceholder: "Emoji suchen",
  emojiClearSearch: "Suche leeren",
  emojiRecent: "Zuletzt verwendet",
  emojiAll: "Alle Emoji",
  emojiResults: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Emoji" : `${count} Emojis`;
  },
  emojiNone: "Kein Emoji passt dazu.",
  emojiLoading: "Emoji werden geladen\u2026",
  emojiLoadFailed: "Emoji konnten nicht geladen werden.",
  emojiRetry: "Emoji erneut laden",
  emojiCategories: "Emoji-Kategorien",
  emojiCategoryLabel: (key: string) => EMOJI_CATEGORY_LABELS[key] ?? key,
  emojiTone: "Hautfarbe",
  emojiToneLabels: ["Standardton", "Heller Hautton", "Mittelheller Hautton", "Mittlerer Hautton",
    "Mitteldunkler Hautton", "Dunkler Hautton"] as const,
  emojiVariantsTitle: (name: string) => `Varianten von ${name}`,
  emojiBack: "Zurück zu Emoji",
  pickEmoji: (name: string) => `Füge ${name} hinzu`,
} as const;
