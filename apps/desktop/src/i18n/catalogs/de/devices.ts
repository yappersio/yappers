import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Gerät entfernt",
  thisDeviceRevoked: "Dieses Gerät wurde entfernt",
  thisDeviceRevokedDetail: "Dieses Gerät kann sich nicht mehr verbinden. Nutze deine Wiederherstellungswörter oder ein anderes Gerät, um wieder hineinzukommen.",
  setUpAgain: "Dieses Gerät erneut einrichten",
  setUpAgainTitle: "Dieses Gerät erneut einrichten?",
  setUpAgainDetail:
    "Dieses Gerät beginnt neu mit der Kopplung oder der Wiederherstellung aus deinen Wörtern. Die alten Daten bleiben auf diesem Computer beiseite, sie werden nicht gelöscht.",
  setUpAgainConfirm: "Erneut einrichten",
  title: "Geräte",
  backToSettings: "Zurück zu den Einstellungen",
  fieldTitle: "Gerätekarte",
  archiveTitle: "Entfernte Geräte",
  connectedTitle: "Verbindungen",

  connectedRefresh: "Aktualisieren",
  connectedLoading: "Verbindungen werden geladen…",
  connectedUpdating: "Verbindungen werden aktualisiert…",
  connectedUnavailable: "Live-Verbindungsdetails sind noch nicht verfügbar.",
  connectedUnavailableHint: "Versuche es erneut, wenn das Netzwerk bereit ist.",
  orbitFailed: "Die Gerätekarte konnte nicht angezeigt werden.",
  connectedReadFailed: "Verbindungsaktualisierung fehlgeschlagen",
  connectedRetryHint: "Versuche erneut, die aktuellen Verbindungen zu lesen.",
  connectedEmpty: "Gerade mit niemandem verbunden.",
  connectedPartial: "Einige Verbindungen fehlen möglicherweise in dieser Auslesung.",
  connectedCaptured: "Zuletzt gelesen",
  connectedCount: (count: number, partial: boolean) => `${partial ? "Mindestens " : ""}${count} verbunden`,
  connectedServersTitle: "Server",
  connectedOtherTitle: "Weitere Verbindungen",
  connectedServerMailbox: "Briefkasten",
  connectedServerPush: "Benachrichtigungsserver",
  connectedServerMirror: (space: string) => `Space-Spiegel: ${space}`,
  connectedServerMirrorGeneric: "Space-Spiegel",
  connectedFriend: "Freund",
  connectedMember: "Space-Mitglied",
  connectedBot: "Bot",
  connectedPairing: "Kopplung",
  connectedFriendRequest: "Freundschaftsanfrage",
  connectedJoinRequest: "Beitrittsanfrage",
  connectedUnknown: "Unbekannte Verbindung",
  connectedDirectLan: "Direkt · gleiches Netzwerk",
  connectedDirectInternet: "Direkt · Internet",
  connectedRelayHost: (host: string) => `Relay · ${host}`,
  connectedSince: "Verbunden seit",
  logDmReceived: "DM empfangen",
  logDmSent: "DM gesendet",
  logReadReceipt: "Lesebestätigung",
  logSpaceMessage: (space: string | null) => space === null ? "Space-Nachricht" : `Space-Nachricht · ${space}`,
  logMailboxFetch: "Briefkasten abgefragt",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Direkt" : path === "relayed" ? "Über Relay" : "Pfad unbekannt",
  ledgerTitle: "Deine Geräte",
  ledgerDescription: "Zuerst dieses Gerät, dann deine anderen Geräte.",
  hideRemoved: "Entfernte Geräte ausblenden",
  securityNotesTitle: "Sicherheitshinweise",
  rootSeedNote:
    "Deine Wiederherstellungswörter kontrollieren dein Konto. Sie werden nie an ein gekoppeltes Gerät gesendet.",
  pairingNote:
    "Fügt deinem Konto ein Gerät hinzu. Es kann einen Moment dauern, bis es aufholt.",
  revocationNote:
    "Beim Entfernen wird ein Gerät abgemeldet. Was es bereits hat, kann es nicht löschen.",
  emptyTitle: "Dieses Gerät ist nicht aufgeführt",
  emptyDescription:
    "Noch nicht in deiner Geräteliste. Versuche es gleich erneut.",
  unavailableTitle: "Geräte sind noch nicht verfügbar",
  unavailableDescription:
    "Dein Konto hat seine Geräteliste noch nicht geladen. Versuche es erneut.",
  onlyThisDeviceTitle: "Bisher nur dieses Gerät",
  onlyThisDeviceDescription:
    "Koppele ein weiteres Gerät, um Yappers auch dort zu nutzen.",
  activeCount: (count: number) => `${count} angemeldet`,
  pendingCount: (count: number) => `${count} nicht gekoppelt`,
  inactiveCount: (count: number) => `${count} inaktiv`,
  conflictCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${count} ${plural === "one" ? "braucht" : "brauchen"} Aufmerksamkeit`;
  },
  revokedCount: (count: number) => `${count} entfernt`,
  openDetails: (name: string) => `Details für ${name} öffnen`,
  inspectorTitle: "Gerätedetails",
  closeDetails: "Gerätedetails schließen",
  connectionOnline: "Online",
  connectionChecking: "Verbindung wird geprüft",
  connectionOffline: "Offline",
  connectionUnknown: "Verbindung unbekannt",
  statusLabel: "Status",
  nameLabel: "Name",
  platformLabel: "Plattform",
  addedLabel: "Hinzugefügt",
  lastSeenLabel: "Zuletzt gesehen",
  rename: "Umbenennen",
  renameTitle: "Dieses Gerät umbenennen",
  renameDescription: "Der Name, den deine anderen Geräte für dieses sehen.",
  renameLabel: "Gerätename",
  renameReset: "Computernamen verwenden",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "Geräte-ID",
  keyVersion: "Schlüsselversion",
  endpoint: "Netzwerk-ID",
  endpointNotProjected: "Nicht verfügbar",
  copyDeviceId: "Geräte-ID kopieren",
  copyEndpointId: "Netzwerk-ID kopieren",
  copyManifestId: "Gerätelisten-ID kopieren",
  deviceIdCopied: "Geräte-ID kopiert.",
  deviceIdCopyFailed: "Geräte-ID konnte nicht kopiert werden.",
  endpointIdCopied: "Netzwerk-ID kopiert.",
  endpointIdCopyFailed: "Netzwerk-ID konnte nicht kopiert werden.",
  manifestCopied: "Gerätelisten-ID kopiert.",
  manifestCopyFailed: "Gerätelisten-ID konnte nicht kopiert werden.",
  technicalDetails: "Technische Details",
  manifestId: "Gerätelisten-ID",
  revokeExplanation:
    "Meldet dieses Gerät ab. Es kann keine neuen Nachrichten lesen oder für dich handeln.",
  revokeLocalNote:
    "Du verwendest dieses Gerät, daher kann es von hier nicht entfernt werden.",
  revokedNote: "Dieses Gerät wurde von deinem Konto abgemeldet.",
  revokeNeedsAdminNote:
    "Um Geräte zu entfernen, aktiviere die Administration auf diesem Gerät mit deinen Wiederherstellungswörtern.",
  revokeUnavailableNote: "Dieses Gerät kann gerade nicht entfernt werden.",
  removedTitle: "Gerät nicht gefunden",
  removedDescription:
    "Dieses Gerät ist nicht mehr in der Geräteliste deines Kontos.",
  detailHelp:
    "Zeigt eines deiner Geräte. Beim Entfernen wird es von deinem Konto abgemeldet.",
  comparisonTitle: "Prüfe die Wörter",
  comparisonApproverStep: "Das neue Gerät zeigt vier Wörter. Fahre nur fort, wenn sie gleich sind.",
  comparisonApproverAccount: "Hinzufügen zu",
  comparisonNoName: "Kein Name festgelegt",
  comparisonMatch: "Gleich",
  comparisonMismatch: "Verschieden",
  comparisonApproverConfirmed: "Warten auf das neue Gerät…",
  comparisonWhy: "Warum Wörter?",
  comparisonWhyBody:
    "Übereinstimmende Wörter bedeuten, dass deine beiden Geräte miteinander sprechen, nicht mit jemandem, der deinen Code kopiert hat. Keine Wörter auf dem anderen Gerät? Wähle „Wörter stimmen nicht überein“.",
  pairingAuthorityExplanation:
    "Das neue Gerät erhält vollen Zugriff auf dein Konto.",
  pairingEnterCode: "Code stattdessen eingeben",
  showCodeStep: "Wähle auf deinem neuen Gerät „Anderes Gerät koppeln“. Ein Telefon scannt diesen QR-Code; ein Computer tippt den Kurzcode ein.",
  shortCodeLabel: "Kurzcode",
  longCodeToggle: "Langen Code anzeigen",
  enterCodeInstead: "Code stattdessen eingeben",
  showCodeInstead: "Stattdessen einen Code anzeigen",
  codeExpired: "Dieser Code ist abgelaufen.",
  newCode: "Neuer Code",
  keepCodePrivateBody:
    "Scanne ihn nur mit deinem eigenen Gerät. Zeige ihn nicht in einer Bildschirmfreigabe oder auf einem Foto.",
  reachingNewDevice: "Verbinden…",
  comparisonApproverStepReverse:
    "Tippe die vier Wörter, die dein neues Gerät zeigt, und wähle dann „Wörter stimmen überein“.",
  comparisonWhyBodyReverse:
    "Keine Wörter auf deinem neuen Gerät? Jemand anderes hat diesen Code verwendet. Wähle „Wörter stimmen nicht überein“.",
  pairingApproved: "Gerät bestätigt",
  pairingApprovedDetail: "Das Gerät wurde hinzugefügt. Es kann einen Moment dauern, bis es aufholt.",
  adminSeedExplanation:
    "Lässt dieses Gerät deine Geräte verwalten. Die Wörter werden gelöscht, sobald du sie absendest.",
  revokeDevice: "Gerät entfernen",
  revokeConfirmTitle: (name: string) => `${name} entfernen?`,
  revokeConfirmDescription:
    "Es kann keine neuen Nachrichten lesen oder für dich handeln. Es behält, was es hat.",
  cleanupLabel: "Auch seine letzten Nachrichten überall löschen",
  cleanupOff: "Aus",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 Stunde" : windowMs === 86_400_000 ? "24 Stunden" : "7 Tage",
  cleanupCounting: "Wird gezählt…",
  cleanupCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return count === 0
      ? "Nichts wird gelöscht"
      : plural === "one"
        ? "1 Nachricht wird gelöscht"
        : `${count} Nachrichten werden gelöscht`;
  },
  cleanupDone: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Nachricht gelöscht" : `${count} Nachrichten gelöscht`;
  },
  revoked: "Gerät entfernt",
  neverConnectedNote: "Dieses Gerät hat die Kopplung nie abgeschlossen.",
  removeDevice: "Entfernen",
  removeConfirmTitle: (name: string) => `${name} entfernen?`,
  removeConfirmDescription: "Es hat die Kopplung nie abgeschlossen. Es wird aus deinem Konto entfernt.",
  removeDone: "Gerät entfernt",
  revokeCommittedDegraded:
    "Das Gerät wurde entfernt, aber einige Ansichten brauchen vielleicht einen Moment zum Aktualisieren.",
  pairDevice: "Gerät koppeln",
  localDevice: "Dieses Gerät",
  otherDevice: (index: number | null) =>
    index === null ? "Ein anderes Gerät" : `Weiteres Gerät ${index}`,
  enableAdmin: "Admin aktivieren",
  enableAdminSubtitle: "Gib die Wiederherstellungswörter deines Kontos ein",
  seedWords: "Wiederherstellungswörter",
  seedWordN: (index: number) => `Wiederherstellungswort ${index}`,
  showSeedWords: "Wörter anzeigen",
  pairNewDevice: "Neues Gerät koppeln",

  pairingCode: "Kopplungscode",
  pairingCodeHint: "Der Kurzcode des neuen Geräts (XXXXX-XXXXX) oder sein langer Code.",
  pairingConnecting: "Verbinden…",
  pairingCodeInvalid: "Das ist kein Kopplungscode. Kopiere den ganzen Code vom neuen Gerät.",
  pair: "Koppeln",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Angemeldet";
      case "revoked":
        return "Entfernt";
      case "conflict":
        return "Braucht Aufmerksamkeit";
      case "pending":
        return "Nicht gekoppelt";
      case "inactive":
        return "Inaktiv";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Wird entfernt…";
      case "publishing":
        return "Entfernen wird abgeschlossen…";
      case "failed":
        return "Entfernen wurde nicht abgeschlossen";
    }
  },
  retryRemoval: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "Entfernen erneut versuchen" : `${count} Entfernungen erneut versuchen`;
  },
  removalTitle: "Geräteentfernungen",
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    fetchUnlock: "Entsperre dein Konto, um eine Kopie deines Backups anzufordern.",
    unlockToFetch: "Entsperren und fragen",
    askPending: "Deine vorherige Anfrage läuft noch. Versuche es gleich noch einmal.",
    title: "Dein Konto wird wiederhergestellt",
    connectingDevice: (name: string) => `Verbindung mit deinem Gerät ${name} wird hergestellt…`,
    searching: "Dein Backup wird gesucht",
    searchingDetail:
      "Vertrauenswürdige Freunde bewahren eine verschlüsselte Kopie auf. Das kann ein paar Minuten dauern.",
    found: "Backup gefunden. Wird wiederhergestellt…",
    needsUnlock: "Dein Backup wurde gefunden. Entsperre, um es wiederherzustellen.",
    restore: "Wiederherstellen",
    installed: "Freunde und Spaces wiederhergestellt",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) => {
      const plural = new Intl.PluralRules("de-DE");
      return `${contacts} ${plural.select(contacts) === "one" ? "Freund" : "Freunde"} wiederhergestellt, ${waiting} ${plural.select(waiting) === "one" ? "wartet" : "warten"} auf Freunde, ${failed} nicht bestätigt; ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"} wiederhergestellt.`;
    },
    continueWithoutBackup: "Backup überspringen",
    skipTitle: "Ohne dein Backup starten?",
    skipDescription: "Deine Freunde behalten dein altes Backup vorerst. Sobald du wieder sicherst, ersetzt dein Backup das alte deiner Freunde.",
    continue: "Weiter",
    reviewTitle: "Ungenutzte Geräte entfernen",
    reviewLead: "Bis du sie entfernst, können diese Geräte deine neuen Nachrichten weiterhin lesen.",
    lastSeen: (ago: string) => `Zuletzt gesehen ${ago}`,
    notSeen: "Seit der Wiederherstellung nicht gesehen",
    removeSelected: (count: number) => `Ausgewählte entfernen (${count})`,
    keepAll: "Alle behalten",
    reviewDone: "Fertig",
    removeTitle: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Gerät entfernen?" : `${count} Geräte entfernen?`;
    },
    removeDescription: "Die Geräte bekommen deine Nachrichten nicht mehr. Ein Gerät, das du noch hast, kann erneut gekoppelt werden.",
    removed: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Gerät entfernt" : `${count} Geräte entfernt`;
    },
    removeIncomplete: "Einige Geräte wurden nicht entfernt. Versuche es unter Geräte erneut.",
    removeSkipped: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one"
        ? "1 ausgewähltes Gerät wurde nicht entfernt, weil es nicht mehr infrage kommt."
        : `${count} ausgewählte Geräte wurden nicht entfernt, weil sie nicht mehr infrage kommen.`;
    },
    confirmTitle: "Dein Backup wurde gefunden",
    settingsOverwrite: "Beim Abschließen der Wiederherstellung können die Einstellungen auf diesem Gerät durch die Einstellungen aus dem Backup ersetzt werden.",
    targetChanged: "Dieses Backup kann nicht mehr wiederhergestellt werden.",
    searchFailed: "Die Suche nach dem Backup konnte nicht abgeschlossen werden.",
    confirmBody: (holder: string | null) =>
      `${holder ?? "Ein vertrauenswürdiger Freund"} bewahrt eine Kopie deines Backups auf. Wiederherstellen?`,
    confirmMade: "Erstellt",
    confirmFound: "Gefunden",
    confirmHolds: "Enthält",
    holds: (contacts: number, spaces: number) => {
      const plural = new Intl.PluralRules("de-DE");
      return `${contacts} ${plural.select(contacts) === "one" ? "Freund" : "Freunde"}, ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}`;
    },
    notNow: "Nicht jetzt",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `Es gibt ein neueres Backup dieses Kontos (Version ${newer}). Diese Kopie ist älter: Wenn du sie installierst, kommt ein früherer Stand zurück.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "Diese Personen haben als deine Freunde geantwortet",
      lead: "Markiere, wen du wieder als Freund willst. Nur sie bekommen eine Freundschaftsanfrage, die anderen nichts.",
      send: "Freundschaftsanfragen senden",
    },
    unused: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one"
        ? "1 Gerät wurde eine Weile nicht gesehen und kann neue Nachrichten weiterhin lesen."
        : `${count} Geräte wurden eine Weile nicht gesehen und können neue Nachrichten weiterhin lesen.`;
    },
    unusedWhere: "Entferne es auf einem Gerät mit deinen Wiederherstellungswörtern.",
    review: "Prüfen",
    stillUse: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "Ich nutze es noch" : "Ich nutze sie noch";
    },
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Freund fragen",
    ask: {
      title: "Von einem Freund wiederherstellen",
      lead: "Frage einen vertrauenswürdigen Freund, der dein Backup aufbewahrt: Gib seinen Freundescode ein oder wähle ihn aus.",
      codeLabel: "Freundescode",
      friendsLabel: "Deine Freunde",
      send: "Fragen",
      connecting: (name: string | null) => (name === null ? "Verbindung zu deinem Freund…" : `Verbindung zu ${name}…`),
      found: (name: string | null) => (name === null ? "Dein Backup wurde gefunden" : `${name} hat dein Backup`),
      restoring: "Deine Freunde und Spaces werden wiederhergestellt…",
      back: (contacts: number, spaces: number) => {
        const plural = new Intl.PluralRules("de-DE");
        return `Zurück: ${contacts} ${plural.select(contacts) === "one" ? "Freund" : "Freunde"}, ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}.`;
      },
      reason: {
        incomplete: "Einige Einträge konnten noch nicht wiederhergestellt werden. Die verschlüsselte Kopie bleibt gespeichert. Versuche es nach der Gerätesynchronisierung erneut.",
        no_copy: "Dieser Freund bewahrt dein Backup nicht auf. Versuche einen anderen Freund.",
        unreachable: "Dieser Freund war nicht erreichbar. Bitte ihn, Yappers zu öffnen, und versuche es dann erneut.",
        invalid_code: "Dieser Code hat nicht funktioniert. Prüfe ihn oder versuche einen anderen Freund.",
        needs_unlock: "Dein Backup wurde gefunden. Entsperre, um es wiederherzustellen.",
      } as Record<string, string>,
      settingsEntry: "Mein Backup holen",
      // Owner request 2026-11-06: a friend's copy on a working device adds only what is missing.
      merge: {
        title: "Fehlendes hinzufügen?",
        description: "Nur was diesem Gerät fehlt, kommt aus dem Backup, und hier wird nichts entfernt. Freunde, die du entfernt hast, und Spaces, die du seither verlassen hast, bleiben so.",
        confirm: "Fehlendes hinzufügen",
        keptBy: "Aufbewahrt von",
        friends: "Freunde",
        spaces: "Spaces",
        settings: "Einstellungen",
        nothingTitle: "Nichts Neues in diesem Backup",
        nothingDetail: "Dieses Gerät hat bereits alles darin.",
        added: (friends: number, spaces: number, settings: number) => {
          const plural = new Intl.PluralRules("de-DE");
          const parts = [
            friends > 0 ? `${friends} ${plural.select(friends) === "one" ? "Freund" : "Freunde"}` : null,
            spaces > 0 ? `${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}` : null,
            settings > 0 ? `${settings} ${plural.select(settings) === "one" ? "Einstellung" : "Einstellungen"}` : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Backup zusammengeführt" : `Hinzugefügt: ${parts.join(", ")}`;
        },
      },
      summary: {
        searching: "Suche bei deinen Freunden läuft weiter",
        restoring: "Wird wiederhergestellt…",
        waiting: "Gefunden, wartet auf dich",
        restored: "Wiederhergestellt",
        not_found: "Noch nicht gefunden",
      },
    },
  },
  orbitLabel: "Verbindungsorbit: dieses Gerät in der Mitte, jede Verbindung auf ihrer eigenen Bahn",
  orbitRelayVia: (host: string) => `Relay · ${host}`,
  orbitDirect: "Direkt",
  orbitOffline: "Offline",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Relay-Server · ${host}`,
  networkThisDevice: "Dieses Gerät",
  networkDevice: "Gerät",
  networkHomeRelay: "Heim-Relay",
  networkPrivacy: "Privater Modus",
  networkPrivacyState: (on: boolean) => on ? "An" : "Aus",
  networkLinks: "Verbindungen",
  networkLinksValue: (direct: number, relayed: number) => `${direct} direkt · ${relayed} über Relay`,
  activityTitle: "Aktivität",
  mapInfoLabel: "Über die Gerätekarte",
  hudYou: "Du",
  hudAbstract: "Orte abstrakt · keine IP",
  legendDirect: "Direkt",
  legendRelay: "Über ein Relay",
  logTyping: "tippt",
  error: (code: string): string => commandErrorMessage("de", code, "devices.error"),
} as const;
