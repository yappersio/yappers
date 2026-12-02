// de mirror of ../en/community.ts (see that file's own doc).

import type { CommunityError } from "../../../bridge/communityCatalogBridge";
import type { MessageCatalog } from "../../types";

export const communityMessages: MessageCatalog["community"] = {
  relaysTitle: "Community-Relays",
  relaysDescription: "Relays, die andere Leute betreiben. Sie können deine Nachrichten nie lesen, sehen aber deine IP-Adresse, mit wem du dich wann verbindest, und können deinen Datenverkehr bremsen oder verwerfen. Unsere Standard-Relays bleiben dein Standard.",
  mailboxesTitle: "Community-Briefkästen",
  mailboxesDescription: "Briefkästen, die andere Leute betreiben. Sie können deine Nachrichten nie lesen, bewahren aber deine verschlüsselte Offline-Post auf, sehen, wann sich deine Geräte verbinden und wie groß Nachrichten sind, und können die Zustellung verfehlen.",
  useRelay: "Dieses Relay nutzen",
  useMailbox: "Diesen Briefkasten nutzen",
  inUse: "In Benutzung",
  noLongerListed: "Nicht mehr gelistet",
  noLongerListedNote: "Die Community-Liste führt diesen Eintrag nicht mehr. Er bleibt ausgewählt, bis du ihn änderst.",
  refresh: "Liste aktualisieren",
  refreshing: "Wird aktualisiert...",
  updated: (time: string) => `Liste vom ${time}`,
  empty: "Noch keine Community-Liste.",
  loadFailed: "Die Community-Liste konnte nicht gelesen werden.",
  privacyBlocked: "Im Privatsphäre-Modus nicht verfügbar: Die Liste kommt direkt von GitHub, das deine IP-Adresse sehen würde, deshalb lädt der Privatsphäre-Modus sie nie. Eine gespeicherte Liste wird weiter angezeigt; schalte den Privatsphäre-Modus aus, um zu aktualisieren. Prüfungen sind ebenfalls aus.",
  latencyChecking: "Wird geprüft...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "Keine Antwort",
  operator: (name: string) => `Betrieben von ${name}`,
  contact: "Kontakt",
  access: { public: "Offene Anmeldung", private: "Nur mit Einladung" },
  relayLimit: "Höchstens drei Relays. Entferne zuerst eines.",
  saveHint: "Angehakte Relays gelten, sobald du speicherst. Antworten sie nicht, übernehmen die Standard-Relays.",
  check: "Prüfen",
  checkAll: "Alle prüfen",
  checksOff: "Eine Prüfung verbindet sich direkt mit dem Server, daher ist sie im Privatsphäre-Modus und im lokalen Netz aus.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "Die Liste konnte nicht aktualisiert werden; die gespeicherte wird angezeigt.";
      case "too_large":
        return "Die neue Liste war zu groß; die gespeicherte wird angezeigt.";
      case "bad_signature":
        return "Die neue Liste war nicht von Yappers signiert; die gespeicherte wird angezeigt.";
      case "invalid":
        return "Die neue Liste war fehlerhaft; die gespeicherte wird angezeigt.";
      case "needs_newer_app":
        return "Die neue Liste braucht ein neueres Yappers. Aktualisiere, um sie zu sehen.";
      case "expired":
        return "Die neue Liste ist abgelaufen; die gespeicherte wird angezeigt.";
      case "stale":
        return "Die neue Liste war älter als die gespeicherte; die gespeicherte wird angezeigt.";
    }
  },
};
