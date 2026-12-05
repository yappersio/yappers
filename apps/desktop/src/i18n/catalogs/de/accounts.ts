// Accounts on this device (#156): the switcher in the identity strip, the
// switch status, Settings › Accounts, its rename and remove copy, and the
// routed-wake and startup words the later screens use.

export const accountsMessages = {
  menu: {
    switch: "Konto wechseln",
    add: "Konto hinzufügen",
    manage: "Konten verwalten",
  },
  status: {
    switching: (label: string): string => `Wechsel zu ${label}…`,
    preparing: "Konto wird vorbereitet…",
    busy: "Dieses Konto wird noch geschlossen. Versuche es gleich erneut.",
  },
  tip: {
    oneOnline:
      "Es ist immer nur ein Konto online. Die anderen sammeln Nachrichten und holen auf, wenn du zurückwechselst.",
    wait: "Nachrichten warten bis zu 30 Tage auf ein Konto, das du nicht verwendest.",
  },
  confirm: {
    call: {
      title: "Wechseln und den Anruf verlassen?",
      body: "Dein Anruf, Sprachkanal oder deine Bildschirmfreigabe endet zuerst.",
      ok: "Wechseln",
      cancel: "Bleiben",
    },
    setup: {
      title: "Während der Einrichtung wechseln?",
      body: "Die Einrichtung stoppt und wird fortgesetzt, wenn du zu diesem Konto zurückkehrst.",
    },
  },
  rename: {
    label: "Name auf diesem Gerät",
    tip: "Nur du siehst diesen Namen.",
    toast: "Name gespeichert",
  },
  row: {
    lastUsed: (time: string): string => `Zuletzt verwendet ${time}`,
    attention: "Braucht Aufmerksamkeit",
    setup: "Noch nicht eingerichtet",
    unnamed: "Unbenanntes Konto",
    pushWaiting: "Neue Aktivität",
  },
  remove: {
    title: (label: string): string => `${label} von diesem Gerät entfernen?`,
    body:
      "Die Nachrichten und Schlüssel dieses Kontos auf diesem Gerät werden gelöscht. Um zurückzukommen, brauchst du deine Wiederherstellungswörter oder ein anderes Gerät.",
    ok: "Entfernen",
    inactive: "Wechsle zu diesem Konto, um es zu entfernen.",
    offline: "Benachrichtigungen konnten nicht ausgeschaltet werden. Trotzdem entfernen?",
    toast: "Konto entfernt",
    oldData: {
      title: (label: string): string => `Auch die beiseitegelegten alten Daten von ${label} löschen?`,
      body:
        "Neu beginnen hat die früheren Daten dieses Kontos auf diesem Computer beiseitegelegt. Wenn du das Konto entfernst, werden diese alten Daten und ihre Schlüssel ebenfalls gelöscht, und Daten wiederherstellen kann sie nicht mehr lesen.",
      ok: "Alte Daten auch löschen",
    },
  },
  section: "Konten",
  whileInactive: {
    label: "Wenn nicht in Verwendung",
    off: "Aus",
    offHint: "Nur Push-Benachrichtigungen erreichen es.",
    light: "Hinweise",
    lightHint: "Nachrichten und Anrufe kommen an und benachrichtigen dich.",
    seeder: "Hinweise und Teilen",
    seederHint:
      "Hält auch seine Spaces und Dateien für andere verfügbar. Verbraucht etwas Bandbreite und pausiert bei Akkubetrieb oder getakteten Netzwerken. Zeigt dich als online an, wenn du deinen Status teilst.",
    lockedHint: "Konten mit einem App-Passwort erhalten nur Push-Benachrichtigungen.",
    unavailableHint: "Vorerst erreichen es nur Push-Benachrichtigungen.",
    linkHint: "Personen in deinen Spaces sehen vielleicht, dass diese Konten auf demselben Gerät sind.",
  },
  startup: {
    other: "Anderes Konto verwenden",
    remove: "Dieses Konto von diesem Gerät entfernen",
  },
  onboarding: {
    back: (label: string): string => `Zurück zu ${label}`,
  },
  picker: {
    title: "Konto wählen",
    lead: "Wähle das Konto zum Öffnen. Von den anderen bekommst du weiterhin Nachrichtenbenachrichtigungen.",
    add: "Konto hinzufügen",
    start: "Starten",
    autoOpen: "Beim Start öffnen",
    autoOpenFor: (label: string): string => `${label} beim Start öffnen`,
    autoOpenHint: "Öffnet dieses Konto, sobald Yappers startet.",
    empty: "Noch keine Konten auf diesem Gerät.",
    unread: (count: number): string => `${count} ungelesen`,
    open: (label: string): string => `${label} starten`,
  },
  duplicate: "Dieses Konto ist bereits auf diesem Gerät.",
  notice: {
    activity: (label: string): string => `Neue Aktivität · ${label}`,
    call: (label: string): string => `Anruf auf ${label}`,
    other: "Ein anderes Konto hat vielleicht neue Nachrichten",
  },
  deadhandShortcut: "Funktioniert, solange dieses Konto verwendet wird.",
};
