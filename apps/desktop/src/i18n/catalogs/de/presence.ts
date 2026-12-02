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
  activity: {
    playing: (name: string) => `Spielt ${name}`,
    listening: (name: string) => `Hört ${name}`,
    using: (name: string) => `In ${name}`,
  },
  activitySettings: {
    title: "Aktivitätsstatus",
    description: "Nur dieses Gerät. Standardmäßig aus.",
    master: "Teilen, was ich tue",
    masterDescription:
      "Laufende Spiele und Apps alle paar Sekunden mit einer kleinen eingebauten Liste abgleichen.",
    privacy:
      "Nur der passende App-Name, seine Art und der Startzeitpunkt verlassen dieses Gerät. Deine Prozessliste nie.",
    shareWith: "Teilen mit",
    everyone: "Allen, mit denen ich Präsenz teile",
    friends: "Nur Freunden",
    friendsDescription:
      "Nur Spaces, deren übrige aktuelle Mitglieder alle bestätigte Freunde sind.",
    spaces: "Ausgewählten Spaces",
    chooseSpaces: "Spaces wählen",
    music: "Musik anzeigen",
    musicDescription:
      "Liest die System-Mediasitzung. macOS hat keine öffentliche Now-Playing-API, daher wird Musik dort nicht erkannt.",
    hidden: "Verborgene Apps",
    hiddenDescription: "Eine verborgene App wird nie geteilt, auch nicht während sie läuft.",
    noHidden: "Nichts ist verborgen.",
    custom: "Deine Apps",
    customDescription:
      "Füge eine App hinzu, die der Katalog nicht kennt, über ihren ausführbaren oder App-Namen.",
    customExecutable: "Ausführbarer oder App-Name",
    customName: "Anzeigename",
    customKind: "Art",
    customPlaying: "Spiel",
    customUsing: "App",
    addApp: "App hinzufügen",
    removeApp: (name: string) => `${name} entfernen`,
    preview: "Live-Vorschau",
    previewDescription: "Was andere gerade sehen.",
    previewNothing: "Gerade nichts.",
    previewOff: "Aktivitätsfreigabe ist aus.",
    checkNow: "Jetzt prüfen",
    lastChecked: (time: string) => `${time} geprüft`,
    mobileUnavailable:
      "Die Erkennung läuft am Desktop. Telefone zeigen, was andere teilen, und stellen einen manuellen Status im Profil ein.",
    invalidExecutable: "Gib den ausführbaren oder App-Namen ein.",
    invalidName: "Gib einen Anzeigenamen ein.",
    invalidTooLong: "Dieser Eintrag ist zu lang.",
    tooManyApps: "Entferne eine App, bevor du eine weitere hinzufügst.",
    loadFailedTitle: "Diese Einstellungen konnten nicht geladen werden",
    loadFailed: "Die Aktivitätseinstellungen dieses Geräts konnten nicht gelesen werden.",
    saveFailedTitle: "Diese Änderung wurde nicht gespeichert",
    saveFailed: "Die Aktivitätsfreigabe ist vielleicht aus oder unverändert.",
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
