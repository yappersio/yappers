// Presence and typing (test round 1, T29d and T29e): the typing line above a
// Space channel's composer, and this device's two choices in Settings >
// Privacy. Both choices apply to this device only (ADR 0055 decisions 64 and
// 67), which the words say wherever they could be read the other way.

export const presenceMessages = {
  /**
   * The typing line is assembled around the names, which it draws bold:
   * `<name>` + `one`, `<name>` + `and` + `<name>` + `two`, or `<name>` + `comma` + `<name>` + `and` +
   * `<name>` + `two`; more than three typers are not named.
   */
  typing: {
    one: " schreibt…",
    comma: ", ",
    and: " und ",
    two: " schreiben…",
    several: "Mehrere Personen schreiben…",
  },
  settings: {
    groupTitle: "Präsenz & Tippanzeige",
    groupDescription: "Nur dieses Gerät.",
    shareStatus: "Zeigen, wenn ich online bin",
    shareStatusDescription:
      "Space-Mitglieder sehen, wann du online und zuletzt aktiv warst.",
    typingIndicators: "Tippanzeigen",
    typingIndicatorsDescription:
      "Sieh, wenn andere tippen, und lass sie dich sehen.",
    hiddenNote:
      "Personen mit direkter Verbindung können trotzdem erkennen, dass du online bist.",
    loadFailedTitle: "Einstellungen konnten nicht geladen werden",
    loadFailed: "Die Präsenzeinstellungen dieses Geräts konnten nicht gelesen werden.",
    saveFailedTitle: "Änderung wurde nicht gespeichert",
    saveFailedApplied: "Die Änderung gilt, bis Yappers neu startet.",
    saveFailedUnchanged: "Es wurde nichts geändert.",
    saveFailedUnknown: "Diese Schalter sind vielleicht veraltet. Öffne die Seite neu.",
  },
} as const;
