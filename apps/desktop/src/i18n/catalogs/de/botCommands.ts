import type { MessageCatalog } from "../../types";

/**
 * Slash-Befehle eines Bots (docs/design/bot-accounts.md).
 */
export const botCommandsMessages: MessageCatalog["botCommands"] = {
  listLabel: "Bot-Befehle",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Auswählen",
  yes: "Ja",
  no: "Nein",
  optional: "Optional",
  run: "Ausführen",
  forBot: (bot: string): string => `Antwortet: ${bot}`,
  problem: {
    required: "Bitte ausfüllen",
    integer: "Gib eine ganze Zahl ein",
    number: "Gib eine Zahl ein",
    choice: "Wähle eine der Möglichkeiten",
    boolean: "Wähle Ja oder Nein",
  },
  usedLine: (command: string): string => `hat /${command} verwendet`,
  cardTitle: "Befehle",
  cardEmpty: "Dieser Bot hat keine Befehle.",
  cardLoading: "Befehle werden geladen",
  cardUnavailable: "Die Befehle sind gerade nicht verfügbar.",
  runCommand: (command: string): string => `/${command} ausführen`,
  cannotRun: "Braucht ein neueres Yappers",
  permissionsTitle: "Was er hier darf",
  permissionsAll: "Alles: Er ist hier Admin.",
  permissionsNone: "Nur, was jedes Mitglied darf.",
};
