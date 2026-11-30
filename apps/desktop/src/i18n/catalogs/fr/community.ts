// fr mirror of ../en/community.ts (see that file's own doc).

import type { CommunityError } from "../../../bridge/communityCatalogBridge";
import type { MessageCatalog } from "../../types";

export const communityMessages: MessageCatalog["community"] = {
  relaysTitle: "Relais de la communauté",
  relaysDescription: "Des relais gérés par d'autres personnes. Ils ne peuvent jamais lire tes messages, mais ils voient ton adresse IP, avec qui tu te connectes et quand, et peuvent ralentir ou bloquer ton trafic. Nos relais par défaut restent ton choix par défaut.",
  mailboxesTitle: "Boîtes aux lettres de la communauté",
  mailboxesDescription: "Des boîtes aux lettres gérées par d'autres personnes. Elles ne peuvent jamais lire tes messages, mais elles gardent ton courrier hors ligne chiffré, voient quand tes appareils se connectent et la taille des messages, et peuvent ne pas les livrer.",
  useRelay: "Utiliser ce relais",
  useMailbox: "Utiliser cette boîte",
  inUse: "Utilisée",
  noLongerListed: "Plus dans la liste",
  noLongerListedNote: "La liste de la communauté l'a retiré. Il reste sélectionné jusqu'à ce que tu le changes.",
  refresh: "Actualiser la liste",
  refreshing: "Actualisation...",
  updated: (time: string) => `Liste du ${time}`,
  empty: "Pas encore de liste de la communauté.",
  loadFailed: "La liste de la communauté n'a pas pu être lue.",
  privacyBlocked: "Indisponible en mode confidentialité : la liste vient directement de GitHub, qui verrait ton adresse IP, donc le mode confidentialité ne la télécharge jamais. Une liste enregistrée reste affichée ; désactive le mode confidentialité pour l'actualiser. Les tests sont désactivés aussi.",
  latencyChecking: "Vérification...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "Pas de réponse",
  operator: (name: string) => `Géré par ${name}`,
  contact: "Contact",
  access: { public: "Inscription ouverte", private: "Sur invitation" },
  relayLimit: "Trois relais au maximum. Décoche-en un d'abord.",
  saveHint: "Les relais cochés s'appliquent à l'enregistrement. S'ils ne répondent plus, les relais par défaut prennent le relais.",
  check: "Tester",
  checkAll: "Tout tester",
  checksOff: "Un test se connecte directement au serveur, il est donc désactivé en mode confidentialité et sur le réseau local.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "La liste n'a pas pu être actualisée ; la liste enregistrée est affichée.";
      case "too_large":
        return "La nouvelle liste était trop grande ; la liste enregistrée est affichée.";
      case "bad_signature":
        return "La nouvelle liste n'était pas signée par Yappers ; la liste enregistrée est affichée.";
      case "invalid":
        return "La nouvelle liste était mal formée ; la liste enregistrée est affichée.";
      case "needs_newer_app":
        return "La nouvelle liste demande un Yappers plus récent. Mets à jour pour la voir.";
      case "expired":
        return "La nouvelle liste a expiré ; la liste enregistrée est affichée.";
      case "stale":
        return "La nouvelle liste était plus ancienne que celle enregistrée ; la liste enregistrée est affichée.";
    }
  },
};
