import { commandErrorMessage } from "../../commandErrors";
import type {
  ActivityItemSnapshot,
  ActivityDeliveryIssue,
  ActivityDeliveryReason,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
  DeliveryRetryOutcome,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Netzwerkaktivität",
  recentPackets: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "Neuester 1 Eintrag" : `Neueste ${count} Einträge`;
  },
  showAll: "Alle Aktivitäten anzeigen",
  allActivity: "Alle Netzwerkaktivitäten",
  filters: "Filter",
  directionFilter: "Richtung",
  kindFilter: "Art",
  stateFilter: "Status",
  filterAll: "Alle",
  filterIncoming: "Eingehend",
  filterOutgoing: "Ausgehend",
  filterDelivery: "Zustellung",
  filterFriendControl: "Freundesverwaltung",
  needsAttention: "Braucht Aufmerksamkeit",
  clearFilters: "Leeren",
  noFilterMatches: "Nichts passt zu diesen Filtern.",
  pageNumber: (page: number) => `Seite ${page}`,
  closeActivity: "Aktivität schließen",
  help: "Über Netzwerkaktivität",
  previous: "Zurück",
  next: "Weiter",
  empty: "Noch keine Aktivität.",
  detailsTitle: "Paketdetails",
  technicalDetails: "Technische Details",
  openDetails: (peerName: string) => `Details für ${peerName} öffnen`,
  retry: "Erneut versuchen",
  waiting: "Warten",
  waitingGroup: (count: number, peerName: string, morePages: boolean) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${morePages ? "Mindestens " : ""}${count} ${plural === "one" ? "Nachricht wartet" : "Nachrichten warten"} an ${peerName}`;
  },
  waitingGroupScope: "Öffne die Gruppe, um jede Zustellung zu sehen.",
  deliveryExplanation: "Zustellstatus",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "In der Warteschlange; noch nicht versucht.";
      case "confirmation_pending": return "Warten auf die Bestätigung des Geräts.";
      case "confirmation_unverified": return "Die Antwort hat die Zustellung nicht bestätigt.";
      case "peer_unreachable": return "Das Gerät war nicht erreichbar.";
      case "peer_needs_update": return "Der Kontakt muss Yappers dafür aktualisieren.";
      case "local_failure": return "Dieser Versuch konnte die Zustellung nicht abschließen.";
      case "delivery_stopped": return "Automatische Versuche beendet. Öffne den Chat, um erneut zu senden.";
      case "local_receipt_missing": return "Zustellung erfasst, aber keine Belegdetails hier.";
      case "local_delivery_missing": return "Dieses Gerät hat keine lokalen Zustellungsdetails für diesen Eintrag.";
      case "cancelled": return "Die Versuche wurden auf diesem Gerät abgebrochen.";
      case "expired": return "Der Wiederholungszeitraum der Zustellung ist abgelaufen.";
      case "none": return "Für diesen Eintrag ist kein Zustellungsgrund erfasst.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Du kannst warten; es wird weiter versucht.";
      case "retry": return "Du kannst es von diesem Gerät erneut versuchen.";
      case "open_conversation": return "Öffne die Unterhaltung, um die hier verfügbaren Nachrichten zu prüfen.";
      case "check_other_device": return "Prüfe diesen Chat auf deinem anderen Gerät.";
      case "none": return "Hier ist keine Zustellungsaktion verfügbar.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Basierend auf den lokalen Aufzeichnungen dieses Geräts." : source === "current_attempt"
      ? "Von diesem manuellen Versuch gemeldet." : "Dieses Gerät hat keine bestätigten Details zum Grund.",
  openConversation: "Unterhaltung öffnen",
  actionPending: "Zustellungsaktion läuft…",
  lastManualAction: "Letzte manuelle Aktion",
  noManualAction: "In dieser Sitzung wurde keine manuelle Zustellungsaktion erfasst.",
  targetChanged: "Diese Zustellung hat sich geändert. Öffne die neuesten Details.",
  failureStage: "Fehlerphase des Versuchs",
  /** A retry's failure stage in words; a stage this build does not know is named as it came. */
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Geräteroute des Kontakts wird geprüft";
      case "connect": return "Verbinden";
      case "stream": return "Stream wird geöffnet";
      case "frame": return "Daten werden gesendet";
      case "resource": return "Lokale Ressourcen";
      case "timeout": return "Zeitüberschreitung";
      case "receipt_settlement": return "Beleg wird bestätigt";
      default: return `Unbekannte Phase (${stage})`;
    }
  },
  failureCode: "Diagnosecode des Versuchs",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Versucht: Das Gerät des Kontakts hat die Zustellung bestätigt.";
      case "still_waiting": return "Versucht: Warten weiterhin auf die Zustellbestätigung.";
      case "mailbox_queued": return "Versucht: Eine Briefkastenkopie wurde eingereiht; die Zustellung ist noch nicht bestätigt.";
      case "not_attempted": return "Für diese Anfrage lief kein Zustellungsversuch.";
      case "unavailable": return "Das genaue Ergebnis dieser Anfrage ist nicht verfügbar.";
      case null: return "Kein bestätigtes Ergebnis für diese Zustellung.";
    }
  },
  cancelDelivery: "Zustellung abbrechen",
  confirmCancel: "Diese Zustellung abbrechen?",
  confirmCancelDescription: (peerName: string) => `Stoppt die Versuche an ${peerName}. Eine bereits empfangene Kopie kann nicht zurückgeholt werden.`,
  keep: "Behalten",
  retryPending: "Wiederholungsanfrage ausstehend.",
  cancelResult: (state: DeliveryActionResponse["state"]) =>
    state === "cancelled" ? "Senden abgebrochen." : "Abbruch nicht bestätigt.",
  actionError: (code: string) => commandErrorMessage("de", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Netzwerk nicht eingerichtet";
      case "waiting_for_account":
        return "Warten auf Konto";
      case "starting":
        return "Netzwerk wird gestartet";
      case "ready":
        return "Netzwerk läuft";
      case "error":
        return "Netzwerk braucht Aufmerksamkeit";
      case "stopped":
        return "Netzwerk gestoppt";
    }
  },
  packetId: "Paket-ID",
  deliveryId: "Zustellungs-ID",
  contentType: "Inhaltstyp",
  size: "Größe",
  localRecordDevice: "Gerät des lokalen Eintrags",
  attempt: "Versuch",
  lastAttempt: "Letzter Versuch",
  nextAttempt: "Nächster Versuch",
  terminalTime: "Endzeit",
  outgoingContent: "Ausgehender Inhalt",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Eingehend" : "Ausgehend",
  /** In human words, never the raw packet kind (`contentType` sits in the details panel instead). */
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Direktnachricht";
      case "friend_decision":
        return "Freundschaftsentscheidung";
    }
  },
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Gesendet";
      case "pending":
        return "Ausstehend";
      case "waiting":
        return "Warten";
      case "cancelled":
        return "Abgebrochen";
      case "retrying":
        return "Neuer Versuch";
      case "received":
        return "Empfangen";
      case "failed":
        return "Fehlgeschlagen";
      case "expired":
        return "Abgelaufen";
      case "unavailable":
        return "Nicht verfügbar";
      case "ignored":
        return "Ignoriert";
      case "blocked":
        return "Blockiert";
    }
  },
  providerOutcome: (outcome: ContentProviderActivitySnapshot["outcome"]): string => {
    switch (outcome) {
      case "accepted":
        return "Gesendet";
      case "connected":
        return "Verbunden";
      case "rejected":
        return "Abgelehnt";
      case "rate_limited":
        return "Begrenzt";
      case "timed_out":
        return "Zeitüberschreitung";
      case "retry_scheduled":
        return "Wiederholung geplant";
      case "transport_error":
        return "Verbindungsfehler";
      case "malformed":
      case "invalid_signature":
        return "Ungültige Anfrage";
    }
  },
  error: (code: string): string => commandErrorMessage("de", code, "activity.error"),
} as const;
