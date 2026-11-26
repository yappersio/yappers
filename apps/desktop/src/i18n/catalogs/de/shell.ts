import { commandErrorMessage } from "../../commandErrors";
// Catalog of the shell core (design-system 9): title strip, window controls
// and menu, system navigation, switcher, identity strip, status pill and
// shortcuts. Owned by P2A.

export const shellMessages = {
  /** Route names: the system navigation, the nav column's name and a portal's origin label. */
  routes: {
    workspaces: "Canvas",
    home: "Start",
    people: "Personen",
    messages: "Nachrichten",
    spaces: "Spaces",
    devices: "Geräte",
    activity: "Aktivität",
    settings: "Einstellungen",
  },
  regions: {
    banner: "Yappers",
    sysnav: "Yappers",
    switcher: "Spaces",
  },
  sysnav: {
    more: "Mehr",
    peopleAttention: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `Personen, ${count} ausstehende ${plural === "one" ? "Anfrage" : "Anfragen"}`;
    },
    messagesUnread: (count: number) => `Nachrichten, ${count} ungelesen`,
    settings: "Einstellungen",
  },
  search: {
    label: "Suchen",
  },
  status: {
    online: "Online",
    starting: "Startet\u2026",
    waiting: "Kein Konto",
    offline: "Offline",
    networkError: "Netzwerkfehler",
    notConfigured: "Nicht eingerichtet",
    refreshing: "Wird aktualisiert",
    storageLimited: "Speicher begrenzt",
    storageLimitedDetail:
      "Der Speicher braucht Aufmerksamkeit; was hier liegt, bleibt lesbar.",
    refreshFailed: "Der Status konnte nicht aktualisiert werden.",
    openActivity: (state: string) => `${state}. Netzwerkaktivität öffnen`,
    node: (id: string) => `Node ${id}`,
    jumping: (from: string, to: string) => `Sprung ${from} -> ${to}`,
    jumpingSpoken: (from: string, to: string) => `Sprung von ${from} nach ${to}`,
    paths: (direct: number, relayed: number) => `${direct} direkt \u00b7 ${relayed} Relay`,
  },
  window: {
    menu: "Fenster",
    minimize: "Minimieren",
    maximize: "Maximieren",
    restore: "Wiederherstellen",
    close: "Schließen",
  },
  drawer: {
    open: "Navigation öffnen",
    close: "Navigation schließen",
  },
  switcher: {
    error: "Spaces konnten nicht geladen werden.",
    retry: "Erneut versuchen",
    create: "Neuer Space",
    join: "Mit Code oder Link beitreten",
    addSpace: "Space hinzufügen",
    addSpaceCreateDescription: "Richte deinen eigenen Space ein",
    addSpaceJoin: "Space beitreten",
    addSpaceJoinDescription: "Einladungslink oder Code",
    unread: (count: number) => `${count} ungelesen`,
    voiceLive: "Sprachchat verbunden",
    refreshing: "wird aktualisiert",
    owner: "Eigentümer",
    syncingSpace: "Space wird synchronisiert",
    syncing: {
      connecting: "synchronisiert",
      noPeerReachable: "wartet auf ein Mitglied, das online ist",
      unreachable: "konnte nicht synchronisieren",
    },
    spaceItem: (name: string, facts: readonly string[]) =>
      facts.length === 0 ? name : `${name}, ${facts.join(", ")}`,
    groupItem: (name: string, count: number) => `${name}, Gruppe mit ${count}`,
    itemMenu: (name: string) => `Aktionen für ${name}`,
    pin: "Anheften",
    unpin: "Anheftung aufheben",
    moveEarlier: "Nach oben verschieben",
    moveLater: "Nach unten verschieben",
    moveToGroup: "In Gruppe verschieben",
    newGroup: "Neue Gruppe",
    removeFromGroup: "Aus Gruppe entfernen",
    renameGroup: "Gruppe umbenennen",
    leaveSpace: "Space verlassen",
    leaveFailed: (_code: string) => commandErrorMessage("de", _code, "shell.leaveFailed"),
    layoutFailed: "Die Reihenfolge im Wechsler konnte auf diesem Gerät nicht gespeichert werden.",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
    unread: (count: number) => `${count} ungelesen`,
    voiceHere: "Du bist hier im Sprachkanal",
    owner: "Der Space gehört dir",
  },
  spaceHeader: {
    members: (count: number, formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${formatted} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
    online: (formatted: string) => `${formatted} online`,
    syncing: {
      connecting: "Synchronisiert",
      noPeerReachable: "Wartet auf ein Mitglied, das online ist",
      unreachable: "Konnte nicht synchronisieren",
    },
    retry: "Erneut versuchen",
  },
  /** 0.0.1 test #75: a Space this device is still fetching -- its status dialog, menu and actions. */
  syncingSpace: {
    state: {
      connecting: "Synchronisiert…",
      noPeerReachable: "Wartet auf ein Mitglied, das online ist",
      unreachable: "Konnte nicht synchronisieren",
    },
    step: {
      connecting: "Dieser Space wird von einem Mitglied geladen.",
      noPeerReachable: "Wartet auf ein Mitglied, das online ist",
      unreachable: "Konnte nicht synchronisieren",
    },
    lastTried: (ago: string) => `Zuletzt versucht ${ago}`,
    lastTriedNow: "Gerade eben versucht",
    notTried: "Noch nicht versucht",
    members: (count: number, formatted: string) => {
      if (count === 0) return "Noch kein Mitglied bekannt";
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${formatted} ${plural === "one" ? "Mitglied kann" : "Mitglieder können"} ihn teilen`;
    },
    status: "Sync-Status",
    retry: "Erneut versuchen",
    retrying: "Neuer Versuch",
    retryFailed: (code: string) => commandErrorMessage("de", code),
    leaveTitle: (name: string) => `${name} verlassen?`,
    leaveDetail: "Er verlässt deine Spaces auf allen deinen Geräten. Eine Einladung bringt dich zurück.",
    left: "Space verlassen",
    leaveFailed: (code: string) => commandErrorMessage("de", code, "shell.leaveFailed"),
  },
  /** The link maps of Open Sky, Aperture and the default: how each node is reached, for the list read aloud. */
  linkMap: {
    pathDirect: "direkt",
    pathRelayed: "über Relay",
    pathConnecting: "verbindet",
    pathOnline: "online, keine aktive Verbindung",
    yourDevice: "dein Gerät",
  },
  identity: {
    label: "Dein Konto",
    thisDevice: "Dieses Gerät",
    noProfile: "Richte dein Profil ein",
    online: "Online",
    offline: "Offline",
    appearOffline: "Offline erscheinen",
    deviceOnly: "Nur dieses Gerät",
    statusUnknown: "Status nicht verfügbar",
    changeStatus: (status: string) => `${status}. Status ändern`,
    retryStatus: "Status erneut versuchen",
    mute: "Stummschalten",
    deafen: "Ton aus",
    settings: "Einstellungen",
    loadingFriendCode: "Freundescode wird geladen\u2026",
    gettingFriendCode: "Freundescode wird abgerufen\u2026",
    getFriendCode: "Freundescode abrufen",
    retryFriendCode: "Freundescode erneut versuchen",
    copyFriendCode: (code: string) => `Freundescode ${code} kopieren`,
    copyingFriendCode: "Freundescode wird kopiert\u2026",
    friendCodeHidden: "Freundescode beim Teilen ausgeblendet",
    friendCodeCopied: "Freundescode kopiert",
    friendCodeCopyFailed: "Der Freundescode konnte nicht kopiert werden.",
    friendCodeGetFailed: "Der Freundescode konnte nicht erstellt werden. Versuche es erneut.",
  },
  voiceChip: {
    open: (place: string) => `Sprachchat: ${place}. Sprachpanel öffnen`,
    mute: "Stummschalten",
    unmute: "Ton an",
    leave: "Trennen",
  },
  context: {
    show: "Details anzeigen",
    hide: "Details ausblenden",
    resize: "Detailbereich vergrößern",
    close: "Details schließen",
    fallback: "Details",
  },
  shortcuts: {
    title: "Tastenkürzel",
    description: "Dieselben Tasten funktionieren in jedem Erlebnis.",
    groups: {
      navigation: "Navigation",
      messages: "Nachrichten",
      voice: "Sprachchat",
      general: "Allgemein",
    },
    items: {
      palette: "Befehlspalette öffnen",
      search: "Aktuellen Ort durchsuchen",
      previousSpace: "Vorheriger Space",
      nextSpace: "Nächster Space",
      spaceByNumber: "Space 1 bis 9 in der Reihenfolge des Wechslers",
      previousChannel: "Vorheriger Kanal",
      nextChannel: "Nächster Kanal",
      previousUnread: "Vorheriger Kanal mit ungelesenen Nachrichten",
      nextUnread: "Nächster Kanal mit ungelesenen Nachrichten",
      nextRegion: "Nächster Bereich",
      previousRegion: "Vorheriger Bereich",
      newestToast: "Neueste Benachrichtigung",
      settings: "Einstellungen",
      lock: "Yappers sperren",
      shortcuts: "Tastenkürzel",
      windowMenu: "Fenstermenü",
      contextMenu: "Menü des fokussierten Elements",
      closeLayer: "Schließen, abbrechen oder leeren",
      editLast: "Letzte Nachricht bearbeiten, wenn das Eingabefeld leer ist",
      sharedContent: "Geteilte Medien, Dateien und Links dieser Unterhaltung",
      mute: "Stummschalten",
      deafen: "Ton aus",
      pushToTalk: "Zum Sprechen halten",
    },
    range: (from: string, to: string) => `${from} bis ${to}`,
  },
  keys: {
    ctrl: "Strg",
    alt: "Alt",
    shift: "Umschalt",
    names: {
      ArrowUp: "Oben",
      ArrowDown: "Unten",
      ArrowLeft: "Links",
      ArrowRight: "Rechts",
      Escape: "Esc",
      " ": "Leertaste",
      k: "K",
      f: "F",
      l: "L",
      m: "M",
      d: "D",
      "`": "Gravis",
    },
  },
  notFound: {
    title: "Ziel nicht verfügbar",
    detail:
      "Es wurde möglicherweise entfernt oder wird hier nicht unterstützt.",
    home: "Zurück zum Start",
  },
  routeError: {
    title: "Diese Ansicht konnte nicht geöffnet werden",
    detail: "Etwas ist schiefgelaufen. Deine Daten sind unverändert.",
    reload: "Ansicht neu laden",
  },
} as const;
