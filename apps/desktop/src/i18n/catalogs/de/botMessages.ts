import type { MessageCatalog } from "../../types";

/**
 * Karten und Schaltflächen eines Bots in einer Nachricht (docs/design/bot-accounts.md).
 */
export const botMessagesMessages: MessageCatalog["botMessages"] = {
  card: "Karte",
  actions: (bot: string): string => `Aktionen von ${bot}`,
  waiting: "Warte auf den Bot",
  noResponse: (bot: string): string => `${bot} hat nicht geantwortet`,
  failed: {
    unknown_method: (_bot: string): string => "Das kann der Bot nicht.",
    invalid_params: (_bot: string): string => "Der Bot konnte das nicht lesen.",
    forbidden: (_bot: string): string => "Das kannst du hier nicht nutzen.",
    rate_limited: (_bot: string): string => "Mach etwas langsamer und versuche es erneut.",
    host_unavailable: (bot: string): string => `${bot} ist gerade nicht erreichbar.`,
    timeout: (bot: string): string => `${bot} hat nicht geantwortet`,
    internal: (bot: string): string => `${bot} konnte das nicht verarbeiten.`,
  },
  onlyYou: "Nur du siehst das",
  dismiss: "Schließen",
  choose: "Auswählen",
  send: "Senden",
  pickRange: (min: number, max: number): string => `Wähle ${min} bis ${max}`,
  pickOne: "Wähle eins",
  openLink: (url: string): string => `Link öffnen: ${url}`,
  fields: "Details",
  cardFailed: "Diese Karte konnte nicht angezeigt werden.",
  thumbnail: "Bild",
};
