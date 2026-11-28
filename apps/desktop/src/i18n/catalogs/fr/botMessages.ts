import type { MessageCatalog } from "../../types";

/**
 * Les cartes et boutons d'un bot dans un message (docs/design/bot-accounts.md).
 */
export const botMessagesMessages: MessageCatalog["botMessages"] = {
  card: "Carte",
  actions: (bot: string): string => `Actions de ${bot}`,
  waiting: "En attente du bot",
  noResponse: (bot: string): string => `${bot} n'a pas répondu`,
  failed: {
    unknown_method: (_bot: string): string => "Le bot ne gère pas ça.",
    invalid_params: (_bot: string): string => "Le bot n'a pas pu lire ça.",
    forbidden: (_bot: string): string => "Tu ne peux pas utiliser ça ici.",
    rate_limited: (_bot: string): string => "Ralentis un peu et réessaie.",
    host_unavailable: (bot: string): string => `${bot} n'est pas disponible pour l'instant.`,
    timeout: (bot: string): string => `${bot} n'a pas répondu`,
    internal: (bot: string): string => `${bot} n'a pas pu traiter ça.`,
  },
  onlyYou: "Toi seul peux voir ceci",
  dismiss: "Fermer",
  choose: "Choisir",
  send: "Envoyer",
  pickRange: (min: number, max: number): string => `Choisis de ${min} à ${max}`,
  pickOne: "Choisis-en un",
  openLink: (url: string): string => `Ouvrir le lien : ${url}`,
  fields: "Détails",
  cardFailed: "Impossible d'afficher cette carte.",
  thumbnail: "Image",
};
