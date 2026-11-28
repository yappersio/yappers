import type { MessageCatalog } from "../../types";

/**
 * Commandes slash d'un bot (docs/design/bot-accounts.md).
 */
export const botCommandsMessages: MessageCatalog["botCommands"] = {
  listLabel: "Commandes de bots",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Choisir",
  yes: "Oui",
  no: "Non",
  optional: "Facultatif",
  run: "Lancer",
  forBot: (bot: string): string => `Répondu par ${bot}`,
  problem: {
    required: "Remplis ce champ",
    integer: "Saisis un nombre entier",
    number: "Saisis un nombre",
    choice: "Choisis l'une des options",
    boolean: "Choisis oui ou non",
  },
  usedLine: (command: string): string => `a utilisé /${command}`,
  cardTitle: "Commandes",
  cardEmpty: "Ce bot n'a pas de commandes.",
  cardLoading: "Chargement des commandes",
  cardUnavailable: "Ses commandes ne sont pas disponibles pour le moment.",
  runCommand: (command: string): string => `Lancer /${command}`,
  cannotRun: "Nécessite un Yappers plus récent",
  permissionsTitle: "Ce qu'il peut faire ici",
  permissionsAll: "Tout : il est admin ici.",
  permissionsNone: "Seulement ce que tout membre peut faire.",
};
