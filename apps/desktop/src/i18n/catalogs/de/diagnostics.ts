import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnose",
  description:
    "Für Fehlerberichte. Keine Schlüssel oder Nachrichtentexte enthalten.",
  loading: "Diagnose wird gelesen…",
  refresh: "Diagnose aktualisieren",
  reportLabel: "Bericht",
  reportHint: "Alles unten als reiner Text, zum Einfügen in einen Fehlerbericht.",
  copy: "Diagnose kopieren",
  copied: "Diagnose kopiert",
  copyFailed: "Die Diagnose konnte nicht kopiert werden.",
  logsLabel: "Protokolle",
  logsHint:
    "Aktuelle Protokolle in einer Datei deiner Wahl. Geheimnisse und Nachrichten sind ausgelassen.",
  saveLogs: "Protokolle speichern",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Protokolle teilen",
  shareLogsHint:
    "Aktuelle Protokolle über das Teilen-Menü. Geheimnisse und Nachrichten sind ausgelassen.",
  logsSaved: (destination: string) => `Protokolle gespeichert unter ${destination}`,
  saveLogsFailed: (code: string): string => commandErrorMessage("de", code, "diagnostics.saveLogsFailed"),
  unavailableLabel: "Konnte nicht gelesen werden",
  buildTitle: "Dieser Build",
  version: "Version",
  build: "Build",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · lokale Änderungen" : ""}`,
  frontend: "Frontend",
  networkTitle: "Netzwerk",
  relays: "Relays",
  relaysDefault: "Standard-Relays",
  relaysCustom: "Deine eigenen Relays",
  homeRelay: "Heim-Relay",
  homeRelayNone: "Nicht gemeldet",
  relayConnection: "Relay-Verbindung",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Verbunden";
      case "connecting":
        return "Verbinden";
      case "fell_back":
        return "Dein Relay antwortet nicht; Standard-Relays werden verwendet";
      case "off":
        return "Aus, solange das Netzwerk nicht läuft";
      case "not_reported":
        return "Nicht gemeldet";
    }
  },
  livePaths: "Aktive Pfade",
  paths: (direct: number, relayed: number, unknown: number) =>
    `${direct} direkt, ${relayed} über Relay${unknown > 0 ? `, ${unknown} unbekannt` : ""}`,
  pathsNote: (spaces: number, unread: number) => {
    const plural = new Intl.PluralRules("de-DE").select(spaces);
    return `Pro Space und Person gezählt, über ${plural === "one" ? "1 Space" : `${spaces} Spaces`}` +
      `${unread > 0 ? `; ${unread} konnten nicht gelesen werden` : ""}.`;
  },
  unresolvedRoutes: "Routen ohne Adresse",
  networkProblem: "Netzwerkproblem",
  attachmentTransfersTitle: "Dateiübertragungen",
  attachmentTransferBytes: "Bytes",
  attachmentTransferTime: "Zeit",
  attachmentTransferRanges: "Bereiche",
  attachmentTransferHolders: "Quellen",
  attachmentTransferTransport: "Transport",
  attachmentTransferRetries: "Wiederholungen",
  attachmentTransferStalls: "Stockungen",
  attachmentTransferRtt: "Min. RTT",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "—",
  attachmentTransport: {
    direct: "Direkt",
    relay: "Relay",
    mixed: "Gemischt",
    unknown: "Unbekannt",
  },
  syncTitle: "Sync",
  syncNever: "Noch nicht ausgeführt",
  syncLast: "Letzter Konto-Sync",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "Beim Start";
      case "account_mutation":
        return "Nach einer Kontoänderung";
      case "interval":
        return "Nach Zeitplan";
      case "route_upsert":
        return "Nach einer Routenänderung";
      case "recovery_coalesced":
        return "Nach der Wiederherstellung";
      case "sibling_ahead":
        return "Wenn ein anderes Gerät Neuigkeiten hatte";
      default:
        return "Andere Änderung";
    }
  },
  syncRoutes: "Erreichte Geräte",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) =>
    `${succeeded} von ${considered} erfolgreich, ${deferred} aufgeschoben, ${failed} fehlgeschlagen`,
  syncDocuments: "Verarbeitete Dokumente",
  syncFailures: "Fehler",
  syncFailuresNone: "Keine",
  syncLastFailure: "Letzter Geräte-Sync-Fehler",
  syncSkippedContacts: "Übersprungene Kontakte",
  syncLastGovernanceFailure: "Letzter Fehler beim Sync der Space-Einstellungen",
  // The app's health (R-STORE-8): the diagnostics group and the shell's notice.
  healthTitle: "Zustand",
  healthData: "Lokale Daten",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? "; Prüfungen laufen noch" : "";
    if (damaged === 0 && repaired === 0) return `Keine Probleme gefunden${running}`;
    return `${damaged} beschädigt, ${repaired} repariert${running}`;
  },
  healthStorage: "Speicher",
  healthStorageFull: "Voll",
  healthStorageOk: "Innerhalb des Limits",
  healthStopped: "Gestoppte Dienste",
  healthStoppedNone: "Keine",
  unavailableValue: "Versuche zu aktualisieren",
  networkFailed: "Verbindung fehlgeschlagen",
  syncFailed: "Sync fehlgeschlagen",
  serviceUnknown: "Hintergrunddienst",
  services: {
    content_provider_lifecycle: "Dateiverfügbarkeit",
    protocol_server: "Verbindungen",
    mailbox_poll: "Nachrichtenprüfungen",
    account_restore_service: "Kontowiederherstellung",
    account_recovery_discovery: "Wiederherstellungssuche",
    scoped_room_sessions: "Space-Verbindungen",
    profile_publication: "Profilaktualisierungen",
    profile_photos: "Profilfotos",
    backup_buddies: "Backup-Freunde",
    dm_history: "Nachrichtenverlauf",
    cached_mirrors: "Gespeicherte Spaces",
    attachment_retries: "Dateidownloads",
    account_sync: "Gerätesync",
    route_publication: "Geräteerkennung",
    manifest_refresh: "Kontoaktualisierungen",
    delivery_retry: "Nachrichtenzustellung",
    relationship_publication: "Freundesaktualisierungen",
    friend_resync: "Freundes-Sync",
    relay_fallback: "Verbindungswiederherstellung",
  },
  healthNoticeDamagedTitle: "Einige lokale Daten sind beschädigt",
  healthNoticeDamaged:
    "Teile von Yappers funktionieren möglicherweise nicht. Die Wiederherstellung aus den Wiederherstellungswörtern behebt das.",
  healthNoticeFullTitle: "Der Speicher ist voll",
  healthNoticeFull: "Schaffe Platz, damit neue Dateien aufbewahrt werden können.",
  healthNoticeStoppedTitle: "Ein Hintergrunddienst wurde gestoppt",
  healthNoticeStopped: "Nachrichten kommen möglicherweise verspätet an, bis Yappers neu startet.",
} as const;
