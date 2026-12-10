export const commonMessages = {
  appName: "Yappers",
  close: "Schließen",
  back: "Zurück",
  details: "Details",
  save: "Speichern",
  cancel: "Abbrechen",
  retry: "Erneut versuchen",
  loading: "Wird geladen",
  clear: "Leeren",
  notifications: "Benachrichtigungen",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Panel-Größe ändern",
  unknownPeer: "Unbekannte Person",
  keys: {
    ctrl: "Strg",
  },
  textEditing: {
    menuLabel: "Textbearbeitung",
    undo: "Rückgängig",
    cut: "Ausschneiden",
    copy: "Kopieren",
    paste: "Einfügen",
    pasteFailed: "Einfügen hat nicht geklappt. Drücke stattdessen Strg+V.",
    selectAll: "Alles auswählen",
  },
  dialog: {
    discardTitle: "Änderungen verwerfen?",
    discardDescription: "Deine Änderungen sind nicht gespeichert.",
    discard: "Änderungen verwerfen",
    keepEditing: "Weiter bearbeiten",
  },
  confirm: {
    invalidated: "Dieser Eintrag existiert nicht mehr.",
  },
  windowMenu: {
    label: "Fenster",
    restore: "Wiederherstellen",
    minimize: "Minimieren",
    maximize: "Maximieren",
    close: "Schließen",
  },
  generation: (value: number) => `Generation ${value}`,
  infoTips: {
    relay: {
      label: "Was ist ein Relay-Server?",
      text: "Wenn dein Gerät jemanden nicht direkt erreichen kann, leitet ein Relay-Server den verschlüsselten Datenverkehr weiter. Er kann nichts lesen. Jeder kann ein eigenes unabhängiges Relay betreiben.",
    },
    spaceRelays: {
      label: "Was sind Space-Relay-Server?",
      text: "Relay-Server, die dieser Space seinen Mitgliedern empfiehlt. Deine eigenen Verbindungseinstellungen gehen immer vor.",
    },
    mailbox: {
      label: "Was ist der Briefkasten?",
      text: "Bewahrt verschlüsselte Nachrichten für dich auf, während Yappers geschlossen ist, und übergibt sie dir, wenn du zurück bist. Er kann sie nicht lesen. Jeder kann einen eigenen Briefkasten-Server betreiben und nutzen.",
    },
    contribution: {
      label: "Was sind Kopien?",
      text: "Dein Gerät bewahrt verschlüsselte Kopien von Space-Dateien auf, die du öffnest, und gibt sie an andere Mitglieder weiter, damit Dateien auch dann öffnen, wenn ihr Absender offline ist. Dateien aus Direktnachrichten werden nie weitergegeben.",
    },
    privateMode: {
      label: "Was ist der private Modus?",
      text: "Im privaten Modus läuft alles über Relay-Server, sodass niemand deine IP-Adresse sieht. Anrufe und Bildschirmfreigaben können an Qualität verlieren. Jeder kann ein eigenes unabhängiges Relay betreiben.",
    },
    trustedFriend: {
      label: "Was ist ein vertrauenswürdiger Freund?",
      text: "Wenn du den Zugriff auf deine Geräte verlierst, kannst du die Backups deines Freundes zurückholen, nachdem du dich mit deinen Wiederherstellungswörtern angemeldet hast. Backups werden regelmäßig aktualisiert.",
    },
    trustedPending: {
      label: "Worauf wird gewartet?",
      text: (name: string) =>
        `Sobald ${name} dich ebenfalls als vertrauenswürdigen Freund hinzufügt, kannst du deine Daten von deinen Freunden herunterladen, falls du den Zugriff auf deine Geräte verlierst.`,
    },
    mirror: {
      label: "Was ist ein Spiegelgerät?",
      text: "Ein Spiegelgerät speichert die Nachrichten und Dateien des Space und stellt sie Mitgliedern bereit, damit der Space verfügbar bleibt, wenn andere offline sind.",
    },
    spaceWaker: {
      label: "Was bewirkt das Aufwecken schlafender Mitglieder?",
      text: "Dieses Gerät beobachtet neue Aktivität im Space und bittet den Briefkasten jedes schlafenden Mitglieds um ein inhaltsfreies Aufwecken. Deren Telefone rufen den Hinweis selbst ab und zeigen ihn an. Nur der Eigentümer eines Space, ein Admin oder ein Spiegelgerät darf das.",
    },
    cache: {
      label: "Was ist der Cache?",
      text: "Dateien anderer, die du in Spaces geöffnet hast, bleiben auf diesem Gerät, damit sie beim nächsten Mal sofort öffnen. Dateien aus deinen Chats werden getrennt aufbewahrt.",
    },
    devicePairing: {
      label: "Was ist Gerätekopplung?",
      text: "Beim Koppeln fügst du deinem Konto ein weiteres Telefon oder einen Computer hinzu. Deine Chats und Spaces kommen mit, und du kannst das Gerät jederzeit entfernen.",
    },
    accountId: {
      label: "Was ist die Konto-ID?",
      text: "Die dauerhafte ID deines Kontos. Teile sie, um Freunde hinzuzufügen, eigene Server einzurichten oder wenn du Support brauchst. Sie ändert sich nie.",
    },
    theme: {
      label: "Was ist ein Theme?",
      text: "Eine Theme-Datei ändert die Farben eines eingebauten Layouts. Sie kann Farben und einige strukturelle Entscheidungen ändern, aber nie Layout, Verhalten oder die Sicherheitsflächen der App.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    tebibyte: "TB",
    mebibytesPerSecond: "MB/s",
    day: "Tage",
  },
  fileFilters: {
    zip: "ZIP-Archiv",
    text: "Text",
    backup: "Yappers-Konto-Backup",
  },
} as const;
