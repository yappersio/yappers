// A Space's word filter and its review queue (test round 1, T34; Discord's AutoMod is the model):
// Space settings > Moderation (the rule editor and the queue of held messages), the note a held message
// wears in the timeline, and what the composer says before a send. The words never promise more than
// the filter keeps: every member's Hub applies the same signed list, but a modified app can still
// read a held message on its own device.

/** "1 word", "12 words". */
function words(count: number): string {
  const plural = new Intl.PluralRules("de-DE").select(count);
  return plural === "one" ? "1 Wort" : `${count} Wörter`;
}

export const wordFilterMessages = {
  // Space settings > Moderation.
  section: {
    filterTitle: "Wortfilter",
    filterLead:
      "Maskiere, halte zurück oder blockiere Wörter in diesem Space.",
    honesty:
      "Eine veränderte App kann zurückgehaltene Nachrichten weiterhin lesen.",
    loading: "Wortfilter wird geladen",
    loadFailedTitle: "Filter konnte nicht geladen werden",
    noPermission: "Zum Ändern des Wortfilters brauchst du die Berechtigung zum Moderieren von Nachrichten.",

    addLabel: "Wörter hinzufügen",
    addPlaceholder: "spam, spam*",
    addHint:
      "Mit Kommas trennen. Ein * am Ende trifft Präfixe: spam* erfasst Spammer.",
    addAction: "Hinzufügen",
    actionLabel: "Wenn eine Nachricht eines enthält",
    actions: {
      mask: "Maskieren",
      hold: "Zur Prüfung zurückhalten",
      block: "Blockieren",
    },
    actionHints: {
      mask: "Zeigt *** statt des Wortes, in jeder Nachricht.",
      hold: "Verbirgt sie vor allen außer dem Autor und Moderatoren, bis sie genehmigt ist.",
      block: "Hält sie zurück, und die App des Absenders weigert sich, sie zu senden.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Tippe zuerst ein Wort ein.";
        case "star":
          return "Nur ein * am Ende ist erlaubt, wie in spam*.";
        case "too_long":
          return "Zu lang: Halte Wörter kurz.";
        case "control":
          return "Entferne Zeilenumbrüche und Sonderzeichen.";
        case "no_letter":
          return "Ein Wort braucht mindestens einen Buchstaben oder eine Ziffer.";
        case "duplicate":
          return `„${label}“ steht bereits in der Liste.`;
        case "limit":
          return "Die Liste ist voll: höchstens 1.000 Wörter.";
        default:
          return "Dieses Wort kann nicht hinzugefügt werden.";
      }
    },
    added: (count: number): string => `${words(count)} hinzugefügt.`,
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name = action === "mask" ? "Maskiert" : action === "hold" ? "Zur Prüfung zurückgehalten" : "Blockiert";
      return `${name} (${count})`;
    },
    noEntries: "Noch keine Wörter. Füge oben welche hinzu oder aktiviere eine eingebaute Liste.",
    removeEntry: (label: string): string => `Entferne ${label}`,
    prefixEntry: (label: string): string => `${label}, jedes Wort, das damit beginnt`,

    presetsTitle: "Eingebaute Listen",
    presetsLead:
      "Gängige Listen für vulgäre Sprache. Die Wörter darin bleiben verborgen.",
    presetNames: { english: "Englische Liste", turkish: "Türkische Liste" },
    presetOff: "Aus",

    holdDaysLabel: "Zurückgehaltene Nachrichten warten",
    holdDaysUnit: "Tage",
    holdDaysHint:
      "Nicht genehmigte zurückgehaltene Nachrichten werden nach so vielen Tagen gelöscht.",
    holdDaysRange: "Zwischen 1 und 90 Tagen.",
    holdDaysDecrement: "Einen Tag weniger",
    holdDaysIncrement: "Einen Tag mehr",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} von ${max.toLocaleString("de-DE")} Wörtern. Jedes Wort hat höchstens ${bytes} Bytes.`,
    save: "Wortfilter speichern",
    revert: "Änderungen rückgängig machen",
    saved: "Wortfilter gespeichert.",
    nothingChanged: "Nichts geändert.",
    saveFailed: "Der Wortfilter konnte nicht gespeichert werden.",
    changedElsewhereTitle: "Filter anderswo geändert",
    changedElsewhere:
      "Ein anderer Moderator hat Änderungen gespeichert. Lade neu, um sie zu sehen; deine gehen verloren.",
    reload: "Neu laden",
    saveConfirmTitle: "Wortfilter speichern?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(words(removedWords));
      if (offLists > 0) {
        const plural = new Intl.PluralRules("de-DE").select(offLists);
        parts.push(plural === "one" ? "1 eingebaute Liste" : `${offLists} eingebaute Listen`);
      }
      const singular = removedWords === 1 && offLists === 0 || removedWords === 0 && offLists === 1;
      return `${parts.join(" und ")} ${singular ? "wird" : "werden"} für alle in diesem Space nicht mehr gefiltert.`;
    },
    saveOverwriteDetail:
      "Ein anderer Moderator hat ihn inzwischen geändert. Beim Speichern werden seine Änderungen ersetzt.",
    saveConfirmAction: "Speichern",
    saveChanged: "Der Wortfilter hat sich geändert, während du überlegt hast. Nichts wurde gespeichert.",

    // The queue of held messages.
    queueTitle: "Zurückgehaltene Nachrichten",
    queueLead:
      "Zurückgehaltene Nachrichten warten hier, sichtbar nur für den Autor und Moderatoren.",
    queueEmpty: "Nichts wartet auf Prüfung.",
    queueLoading: "Zurückgehaltene Nachrichten werden geladen",
    queueFailedTitle: "Zurückgehaltene Nachrichten konnten nicht geladen werden",
    queueRefresh: "Aktualisieren",
    queueTruncated: "Die neuesten 200 werden angezeigt.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "ein Kanal, den du nicht sehen kannst",
    queueMatched: (entries: string): string => `Treffer: ${entries}`,
    queueReasons: (reasons: string): string => `Zurückgehalten wegen: ${reasons}`,
    reasons: {
      link: "Links",
      mentions: "Erwähnungen",
      repeat: "wiederholter Text",
      rate: "Nachrichtenrate",
    },
    queueNotReadable: "Diese Nachricht kann auf diesem Gerät noch nicht gelesen werden.",
    queueCount: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Nachricht" : `${count} Nachrichten`;
    },
    approve: "Genehmigen",
    approveLabel: (author: string): string => `Nachricht von ${author} genehmigen`,
    deleteHeld: "Löschen",
    deleteLabel: (author: string): string => `Nachricht von ${author} löschen`,
    approveGone: "Diese Nachricht wartet nicht mehr auf Prüfung.",
    approveFailed: "Die Nachricht konnte nicht genehmigt werden.",
    deleteFailed: "Die Nachricht konnte nicht gelöscht werden.",
    deleteConfirmTitle: "Diese zurückgehaltene Nachricht löschen?",
    deleteConfirmDetail:
      "Sie wird für alle gelöscht, auch für ihren Autor. Das kann nicht rückgängig gemacht werden.",
    deleteConfirmAction: "Nachricht löschen",
    deleteGone: "Diese Nachricht ist bereits weg.",
    approved: "Nachricht genehmigt.",
    deleted: "Nachricht gelöscht.",
    selectAll: "Alle auswählen",
    selectRow: (author: string): string => `Nachricht von ${author} auswählen`,
    selectedCount: (count: number): string => `${count} ausgewählt`,
    approveSelected: "Ausgewählte genehmigen",
    deleteSelected: "Ausgewählte löschen",
    approvedMany: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Nachricht genehmigt." : `${count} Nachrichten genehmigt.`;
    },
    approveManyPartial: (done: number, failed: number): string =>
      `${done} genehmigt, ${failed} konnten nicht genehmigt werden.`,
    deletedMany: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Nachricht gelöscht." : `${count} Nachrichten gelöscht.`;
    },
    deleteManyPartial: (done: number, failed: number): string =>
      `${done} gelöscht, ${failed} konnten nicht gelöscht werden.`,
    deleteManyConfirmTitle: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 zurückgehaltene Nachricht löschen?" : `${count} zurückgehaltene Nachrichten löschen?`;
    },
    deleteManyConfirmAction: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Nachricht löschen" : `${count} Nachrichten löschen`;
    },
    heldNotice: (count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 zurückgehaltene Nachricht" : `${count} zurückgehaltene Nachrichten`;
    },
    heldNoticeReview: "Prüfen",
    heldMenuEntry: (count: number): string => `Zurückgehaltene Nachrichten (${count})`,

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      switch (unit) {
        case "days":
          return plural === "one" ? "Noch 1 Tag" : `Noch ${count} Tage`;
        case "hours":
          return plural === "one" ? "Noch 1 Stunde" : `Noch ${count} Stunden`;
        case "minutes":
          return plural === "one" ? "Noch 1 Minute" : `Noch ${count} Minuten`;
        case "soon":
          return "Weniger als eine Minute";
        case "expired":
          return "Abgelaufen";
      }
    },
  },

  // The note under a held message in the timeline.
  note: {
    waiting: "Wartet auf Prüfung",
    forAuthor: "Nur du und Moderatoren können sie sehen, bis jemand sie genehmigt.",
    forModerator: "Nur der Autor und Moderatoren können sie sehen, bis jemand sie genehmigt.",
    matched: (entries: string): string => `Treffer: ${entries}`,
    approve: "Genehmigen",
    deleteHeld: "Löschen",
  },

  // The composer, before a send.
  composer: {
    blocked: (entries: string): string =>
      `Dieser Space erlaubt nicht: ${entries}. Ändere die Nachricht, um sie zu senden.`,
    heldTitle: "Wartet auf Prüfung",
    held: (entries: string): string =>
      `Ein Moderator muss sie genehmigen, bevor andere sie sehen. Enthalten: ${entries}.`,
  },
} as const;
