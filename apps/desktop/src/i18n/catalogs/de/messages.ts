import { commandErrorMessage } from "../../commandErrors";
export const messagesMessages = {
  mobileNameUnavailable: "Name nicht verfügbar",
  // Direct-message navigation.
  navLabel: "Nachrichten",
  directMessages: "Direktnachrichten",
  searchPeople: "Personen suchen",
  goToPeople: "Zu Personen gehen",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Darstellung",
  appearanceClose: "Darstellung schließen",
  appearanceDefaultsTarget: "Standard für Nachrichten",
  appearanceChatTarget: "Dieser Chat",
  appearanceGroupMessages: "Nachrichten",
  appearanceGroupBackground: "Hintergrund",
  appearanceBackgroundFill: "Füllen",
  appearanceBackgroundNone: "Keins",
  appearanceBackgroundAccent: "Akzent",
  appearanceManagedImage: "Dein Bild",
  appearanceIncomingBubble: "Nachrichten der anderen",
  appearanceOutgoingBubble: "Deine Nachrichten",
  appearanceBubbleRadius: "Blasenradius",
  appearanceNeutral: "Schlicht",
  appearanceSoft: "Weiche Blase",
  appearanceAccent: "Akzentblase",
  appearanceUndo: "Rückgängig",
  appearanceOpen: "Chat-Darstellung",
  appearanceImportBackground: "Bild auswählen",
  appearanceChooseBackground: "JPEG, PNG oder WebP. Es bleibt auf diesem Gerät.",
  appearanceImportingBackground: "Bild wird vorbereitet…",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Wähle ein JPEG-, PNG- oder WebP-Bild.";
      case "source-too-large":
        return "Dieses Bild ist zu groß.";
      case "decode-timeout":
        return "Das Öffnen dieses Bildes hat zu lange gedauert.";
      case "dimensions-too-large":
        return "Dieses Bild hat zu viele Pixel in der Breite oder Höhe.";
      case "output-too-large":
        return "Dieses Bild ist auch nach der Optimierung noch zu groß.";
      case "storage-failed":
        return "Das Bild konnte auf diesem Gerät nicht gespeichert werden.";
      case "decode-failed":
        return "Dieses Bild konnte nicht geöffnet werden.";
    }
  },
  appearanceImageFit: "Bildanpassung",
  appearanceImageCover: "Füllen",
  appearanceImageContain: "Einpassen",
  appearanceImagePositionX: "Horizontale Position",
  appearanceImagePositionY: "Vertikale Position",
  appearanceImageDim: "Abdunkeln",
  appearanceImageBlur: "Weichzeichnen",
  appearanceImageTint: "Tönung",
  appearanceImageTintNone: "Keine",
  appearanceImageTintDark: "Dunkel",
  appearanceImageTintLight: "Hell",
  appearanceBackgroundUnavailable:
    "Dieses Hintergrundbild fehlt oder ist nicht lesbar.",
  appearanceRemoveBackground: "Hintergrund entfernen",
  pixels: (value: string) => `${value} px`,

  // The classic view.
  choosePerson: "Wähle jemanden zum Sprechen",
  openConversationShort: "Unterhaltung öffnen",
  noAcceptedPeopleTitle: "Noch keine Freunde",
  noAcceptedPeople:
    "Sobald du mit jemandem befreundet bist, kannst du hier schreiben.",
  conversationWith: (name: string) => `Unterhaltung mit ${name}`,
  conversationActions: (name: string) => `Unterhaltung mit ${name}: weitere Aktionen`,
  openProfile: (name: string) => `Profil von ${name}`,
  conversationStartDivider: "Anfang des Gesprächs auf diesem Gerät",
  conversationStartEmpty:
    "Sag Hallo.",

  // Timeline.
  timelineLabel: (name: string) => `Nachrichten mit ${name}`,
  loadingHistory: "Unterhaltung wird geladen…",
  loadingOlder: "Ältere Nachrichten werden geladen…",
  retryOlder: "Erneut versuchen",
  olderFailed: (code: string) =>
    commandErrorMessage("de", code, "messages.olderFailed"),
  historyFailedTitle: "Dieser Chat konnte nicht geladen werden",
  historyFailed: (code: string) =>
    commandErrorMessage("de", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("de", code, "messages.historyRefreshFailed"),
  retryHistory: "Erneut versuchen",
  historySyncing: (percent: string) => `Verlauf wird von deinen anderen Geräten synchronisiert… ${percent}`,
  today: "Heute",
  yesterday: "Gestern",
  newMessagesDivider: "Neue Nachrichten",
  needsNewerVersion: "Aktualisiere Yappers, um diese Nachricht zu sehen",
  unreadableMessage: "Diese Nachricht kann nicht gelesen werden",
  jumpToNew: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return count === 0
      ? "Zum Neuesten springen"
      : plural === "one"
        ? "1 neue Nachricht"
        : `${count} neue Nachrichten`;
  },
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  authorYou: "Du",
  messageActions: "Nachrichtenaktionen",
  copyText: "Text kopieren",
  copied: "Kopiert",
  copyFailed: "Kopieren in die Zwischenablage nicht möglich.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Nachricht bearbeiten",
  deleteMessage: "Nachricht löschen",
  editedMarker: "(bearbeitet)",
  saveEdit: "Speichern",
  cancelEdit: "Abbrechen",
  editFailed: "Die Bearbeitung konnte nicht gespeichert werden",
  deleteMessageTitle: "Diese Nachricht löschen?",
  deleteMessageDetail:
    "Sie wird für alle entfernt. Eine veränderte App könnte eine Kopie behalten.",
  changeError: (code: string) => commandErrorMessage("de", code, "messages.changeError"),

  reactionFailed: "Die Reaktion konnte nicht geändert werden",
  pinMessage: "Nachricht anheften",
  unpinMessage: "Anheftung aufheben",
  pinnedMarker: "Angeheftet",
  pinnedOpen: "Angeheftete Nachrichten",
  pinnedClose: "Angeheftete Nachrichten schließen",
  pinnedEmpty: "Noch keine angehefteten Nachrichten in diesem Chat.",
  pinnedLoading: "Angeheftete Nachrichten werden geladen…",
  pinnedErrorTitle: "Angeheftete Nachrichten konnten nicht geladen werden",
  pinnedMore: "Mehr anzeigen",
  pinTimeline: (name: string) => `${name} hat eine Nachricht angeheftet`,
  pinFailed: "Die Nachricht konnte nicht angeheftet werden",
  unpinFailed: "Die Anheftung konnte nicht aufgehoben werden",
  reactionError: (code: string) => commandErrorMessage("de", code, "messages.reactionError"),

  // Composer.
  pokes: {
    action: "Anstupsen",
    menu: (name: string) => `Anstups-Aktionen für ${name}`,
    mute: "Keine Anstupser von dieser Person annehmen",
    unmute: "Anstupser von dieser Person annehmen",
    received: (name: string) => `👋 ${name} hat dich angestupst`,
    peerOff: (name: string) => `${name} nimmt keine Anstupser an`,
    unreachable: "Das Gerät war für den Stups nicht erreichbar.",
    offline: "Nicht online",
    muted: (name: string) => `Du nimmst keine Anstupser von ${name} an`,
    wait: (seconds: number) => `Noch ${seconds} s`,
    unavailable: "Anstupsen ist hier nicht verfügbar",
    selfOff: "Aktiviere „Pokes empfangen“, um Freunde anzustupsen, die es ebenfalls aktiviert haben.",
  },

  composerPlaceholder: (name: string) => `Nachricht an ${name}`,
  mobileComposerPlaceholder: "Nachricht…",
  composerLabel: (name: string) => `Nachricht an ${name}`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Diese Nachricht ist zu lang. Kürze sie zum Senden.",
  send: "Senden",
  sending: "Wird gesendet…",
  sent: "Gesendet",
  retrySend: "Erneut senden",
  resendNeedsFiles: "Erneut senden (wähle die Dateien erneut aus, um sie zu senden)",
  discardMessage: "Verwerfen",
  sendFailed: (code: string) => commandErrorMessage("de", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Wartet auf das Senden";
      case "sending":
        return "Wird gesendet";
      case "notSent":
        return "Nicht gesendet";
      case "sent":
        return "Gesendet";
      case "delivered":
        return "Zugestellt";
      case "read":
        return "Gelesen";
      case "notDelivered":
        return "Nicht zugestellt";
      case "unknown":
        return "Zustellung unbekannt";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Geht nach den Nachrichten davor raus.";
      case "sending":
        return "Deine Nachricht wird gesendet.";
      case "notSent":
        return "Sie wurde nicht gespeichert. Versuche es erneut oder verwirf sie.";
      case "sent":
        return "Von deinem Konto gesendet; kein Beleg auf diesem Gerät.";
      case "delivered":
        return "Ein Gerät der Person hat bestätigt, dass sie ankam.";
      case "read":
        return "Die andere Person hat diese Nachricht gelesen.";
      case "notDelivered":
        return "Die Zustellung wurde beendet. Die Nachricht bleibt auf diesem Gerät.";
      case "unknown":
        return "Der Zustellstatus konnte nicht vollständig aktualisiert werden.";
    }
  },
  // #33: the read of the conversation's message history failed, not delivery.
  deliveryRefreshFailed: (time: string) => `Nachrichtendetails konnten nicht geladen werden · versucht ${time}`,
  deliveryRefreshRetrying: "Nachrichtendetails werden geladen…",
  retryDeliveryFacts: "Erneut versuchen",
  retryDelivery: "Zustellung erneut versuchen",
  retryRequested: "Wiederholung angefordert.",
  retryFailedTitle: "Wiederholung wurde nicht gestartet",
  cancelDelivery: "Zustellung abbrechen",
  cancelDeliveryTitle: "Diese Zustellung abbrechen?",
  cancelDeliveryDetail: (name: string) =>
    `Stoppt die Versuche, ${name} zu erreichen. Die Nachricht bleibt hier.`,
  keepDelivery: "Weiter versuchen",
  cancelRequested: "Senden abgebrochen.",
  cancelNothingTitle: "Nichts abzubrechen",
  cancelNothingDetail: "Diese Zustellung war bereits abgeschlossen.",
  cancelNoLongerNeeded: "Diese Zustellung ist bereits abgeschlossen; nichts abzubrechen.",
  cancelFailedTitle: "Abbrechen hat nicht funktioniert",
  diagnosticCode: (code: string) => `Diagnosecode: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profil",
  profileAdvanced: "Erweitert",
  profileUnavailable: "Profil nicht verfügbar",
  profileUnavailableDetail:
    "Ihr seid nicht mehr befreundet, daher ist das Profil verborgen.",
  profileAbout: "Über mich",
  profileGroupTrust: "Vertrauen",
  profileGroupHistory: "Verlauf",
  profileGroupFriendship: "Freundschaft",
  localControls: "Auf diesem Gerät",
  localControlsDetail:
    "Jedes deiner Geräte führt seinen eigenen Verlauf.",
  clearThisDeviceEllipsis: "Auf diesem Gerät löschen…",
  clearThisDeviceTitle: "Kopie dieses Geräts löschen?",
  clearThisDeviceDetail: (name: string) =>
    `Dein Chat mit ${name} wird von diesem Gerät entfernt. Das kann nicht rückgängig gemacht werden.`,
  clearThisDeviceBoundary:
    "Die Kopie der Person und deine anderen Geräte behalten die Unterhaltung.",
  clearConfirmWord: "löschen",
  clearConfirmPrompt: (word: string) => `Tippe „${word}“ ein, um zu bestätigen`,
  confirmClearThisDevice: "Vom Gerät löschen",
  blockEllipsis: "Blockieren…",
  blockPerson: "Blockieren",
  blockTitle: (name: string) => `${name} blockieren?`,
  blockDetail:
    "Sie kann dir keine Nachrichten senden und keine Profiländerungen sehen. Du kannst die Blockierung jederzeit unter Personen aufheben.",
  // #37: a message's info (when it was sent and when this device received it), and this device's clock.
  messageInfo: "Nachrichteninfo",
  messageSentAt: "Gesendet",
  messageReceivedAt: "Empfangen",
  messageSource: "Quelle",
  messageInfoClockNote: "Gesendet ist die Zeit des Autors; Empfangen ist die Zeit dieses Geräts.",
  clockOff: (amount: string, behind: boolean) => (behind ? `Die Uhr dieses Geräts geht ~${amount} nach` : `Die Uhr dieses Geräts geht ~${amount} vor`),
  clockOffDetail: "Nachrichten verwenden inzwischen die Zeit des Servers, damit ihre Reihenfolge stimmt.",
  clockOffUncorrected: (amount: string) => `Nachrichten tragen die Zeit dieses Geräts, ~${amount} daneben. Stelle die richtige Zeit ein.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} s` : unit === "minute" ? `${value} Min.` : `${value} Std.`,
  clockHowToFix: "So behebst du es",
  clockOpenSettings: "Datum- und Uhrzeiteinstellungen öffnen",
  clockFixTitle: "Die Uhr dieses Geräts korrigieren",
  clockFixLead: "Aktiviere automatisches Datum und Uhrzeit:",
  clockFixSteps: {
    windows: "Einstellungen > Zeit und Sprache > Datum und Uhrzeit: Aktiviere Zeit automatisch festlegen und tippe dann auf Jetzt synchronisieren.",
    macos: "Systemeinstellungen > Allgemein > Datum und Uhrzeit: Aktiviere Datum und Uhrzeit automatisch festlegen.",
    linux: "Führe im Terminal timedatectl set-ntp true aus.",
    android: "Einstellungen > System > Datum und Uhrzeit: Aktiviere Zeit automatisch festlegen.",
    ios: "Einstellungen > Allgemein > Datum und Uhrzeit: Aktiviere Automatisch festlegen.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Verlauf anfordern",
    tipLabel: "Über das Anfordern von Verlauf",
    tip: (name: string) =>
      `Fehlen Chats auf diesem Gerät? Bitte ${name} um die eigene Kopie. Die Person stimmt einmal zu, und die ausgewählten Nachrichten erscheinen hier. Fotos und Dateien laden, wenn du sie öffnest.`,
    rangeLegend: "Wie weit zurück",
    range7: "Letzte 7 Tage",
    range30: "Letzte 30 Tage",
    range90: "Letzte 90 Tage",
    rangeAll: "Alles",
    rangeDays: (days: number) => days === 1 ? "Letzter Tag" : `Letzte ${days} Tage`,
    chooseLine: (name: string) => `${name} stimmt einmal auf der eigenen Seite zu.`,
    ask: (name: string) => `Frage ${name}`,
    waiting: (name: string) => `Warten auf ${name}`,
    getting: (done: number, total: number | null) => {
      if (total !== null) return `${done} von etwa ${total} Nachrichten`;
      const plural = new Intl.PluralRules("de-DE").select(done);
      return plural === "one" ? "1 Nachricht bisher" : `${done} Nachrichten bisher`;
    },
    done: "Verlauf hinzugefügt",
    doneButton: "Fertig",
    ended: "Einige Nachrichten kamen nicht an",
    noAnswer: "Noch keine Antwort",
    askAgain: "Erneut fragen",
    stop: "Stoppen",
    stateAsked: "Gefragt",
    stateGetting: "Nachrichten werden geholt",
    stateAdded: "Hinzugefügt",
    restoreHint: "Ältere Nachrichten sind nicht auf diesem Gerät",
    restoreAction: "Verlauf anfordern",
    dismiss: "Verwerfen",
    messageInfo: (name: string) => `Aus der Kopie von ${name}`,
    restoredMarker: (name: string) => `(aus der Kopie von ${name} wiederhergestellt)`,
    restoredTip: (name: string) => `Diese Nachricht kam nach einer Wiederherstellung aus der Kopie von ${name} zurück. Spätere Bearbeitungen von dir fehlen möglicherweise.`,
    bellRow: (name: string, range: string) => `${name} bittet um deinen Chatverlauf · ${range}`,
    deviceLine: (time: string) => `Von einem Gerät gefragt, das vor ${time} hinzugefügt wurde`,
    cardSend: "Senden",
    cardDecline: "Ablehnen",
    confirmTitle: "Deinen Chatverlauf senden?",
    confirmText: (name: string, range: string) =>
      `${name} erhält deine Kopie dieses Chats (${range}). Stimme nur zu, wenn du sicher bist, dass es wirklich die Person ist.`,
    confirmSend: "Senden",
    sending: "Verlauf wird gesendet",
    sent: "Verlauf gesendet",
    securityBell: (name: string, device: string) =>
      `Der Chatverlauf mit ${name} wurde auf ${device} angefordert`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("de", code, "messages.controlFailed"),
} as const;
