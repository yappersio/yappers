import { commandErrorMessage } from "../../commandErrors";
// The invite dialog (test round 1, wave 3, T41; two tabs since T69): the Friends tab that sends
// each friend their own invite as a message, the view that follows each person's invite, the
// summary it returns with, "Invites you sent", and the Link or code tab with the Space's own code.
// The words for a delivery say only what the app can prove: a message is "queued" once this device
// holds it and "delivered" once a device of theirs confirmed it; anything else is unknown.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";



/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages = {
  title: "Inviter des personnes",
  sendingTitle: "Envoi des invitations",
  description: (spaceName: string) => `Fais entrer des personnes dans ${spaceName}.`,
  sendingDescription: "Chaque personne reçoit sa propre invitation, sous forme de message.",

  // The two tabs.
  tabs: {
    label: "Façons d'inviter",
    friends: "Amis",
    link: "Lien ou code",
  },

  // The Friends tab: one Invite per friend, which turns into that friend's own outcome.
  picker: {
    label: "Amis à inviter",
    search: "Rechercher des amis",
    clearSearch: "Effacer la recherche",
    noMatch: (query: string) => `Aucun ami ne correspond à « ${query} ».`,
    optionCount: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} ami` : `${count} amis`;
    },
    hint: "Chaque ami reçoit sa propre invitation, sous forme de message.",
    pickedCount: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} personne choisie` : `${count} personnes choisies`;
    },
    inviteSelected: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Inviter la personne choisie" : `Inviter les ${count} personnes choisies`;
    },
    inviteOne: "Inviter",
    inviteOneLabel: (name: string) => `Inviter ${name}`,
    sendingOne: (name: string) => `Envoi de l'invitation à ${name}…`,
    sentOne: "Envoyé",
    sentOneLabel: (name: string) => `Invitation envoyée à ${name}`,
    checking: "Vérification des personnes déjà dans ce Space…",
    checkFailed: "Impossible de vérifier qui est déjà dans ce Space.",
    checkRetry: "Réessaie",
    noFriends: "Tu n'as pas encore d'amis à inviter. Ajoute des amis dans Personnes.",
    everyoneIn: "Tous tes amis sont déjà dans ce Space.",
    otherTab: "Partager un lien ou un code",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} est déjà dans ce Space, aucune invitation n'a été envoyée.`;
          case "blocked":
            return `Tu as bloqué ${name}, aucune invitation n'a été envoyée.`;
          case "not_friend":
            return `${name} n'est plus ton ami, aucune invitation n'a été envoyée.`;
        }
      }
      return `${people.length} personnes ont été écartées : elles ont rejoint ce Space ou ne sont plus disponibles.`;
    },
  },

  // The morphed view: one row per person.
  sending: {
    listLabel: "Progression des invitations",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Envoi";
        case "queued":
          return "En file";
        case "delivered":
          return "Livrée";
        case "failed":
          return "Non envoyée";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Envoi de l'invitation…";
        case "queued":
          return "Elle arrivera quand la personne sera en ligne.";
        case "delivered":
          return "La personne a l'invitation.";
      }
    },
    retry: "Réessayer",
    retryLabel: (name: string) => `Réessayer l'invitation pour ${name}`,
    retryAll: "Réessayer les échecs",
    back: "Retour",
    progress: (done: number, total: number) => `${done} sur ${total} terminés`,
    failure: (code: string): string => commandErrorMessage("fr", code, "inviteFlow.failure"),
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    const plural = new Intl.PluralRules("fr-FR");
    if (summary.failed > 0) {
      return `Invitations envoyées : ${sent} sur ${summary.total}, ${summary.failed} en échec. Appuie sur Inviter pour réessayer.`;
    }
    if (summary.queued === 0) {
      return plural.select(summary.total) === "one"
        ? "Invitation livrée."
        : `${summary.total} invitations livrées.`;
    }
    if (summary.delivered === 0) {
      return plural.select(summary.total) === "one"
        ? "Invitation envoyée. Elle arrivera quand la personne sera en ligne."
        : `${summary.total} invitations envoyées. Elles arriveront quand les personnes seront en ligne.`;
    }
    return `${summary.total} invitations envoyées : ${summary.delivered} livrées, ${summary.queued} en route.`;
  },
  dismissSummary: "Ignorer",
  toastTitle: (failed: number): string => (failed > 0 ? "Certaines invitations ne sont pas parties" : "Invitations envoyées"),

  // The Link or code tab: the Space's own code.
  share: {
    policyLoading: "Vérification de qui ce Space laisse entrer…",
    preparing: "Création d'un code d'invitation…",
    retry: "Réessaie",
    works: (remaining: Remaining, until: string): string => {
      const plural = new Intl.PluralRules("fr-FR");
      switch (remaining.unit) {
        case "expired":
          return "Ce code a expiré.";
        case "minutes":
          return plural.select(remaining.count) === "one"
            ? `Valable encore 1 minute (jusqu'à ${until}).`
            : `Valable encore ${remaining.count} minutes (jusqu'à ${until}).`;
        case "hours":
          return plural.select(remaining.count) === "one"
            ? `Valable encore 1 heure (jusqu'à ${until}).`
            : `Valable encore ${remaining.count} heures (jusqu'à ${until}).`;
        case "days":
          return plural.select(remaining.count) === "one"
            ? `Valable encore 1 jour (jusqu'à ${until}).`
            : `Valable encore ${remaining.count} jours (jusqu'à ${until}).`;
      }
    },
    worksUntilRevoked: "Valable jusqu'à ce que tu le révoques.",
    thisSpace: "ce Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Toute personne avec le code rejoint immédiatement."
        : "Toute personne avec le code peut demander à rejoindre.",
    copyText: "Copier le texte d'invitation",
    copied: "Copié",
    copyFailed: "Impossible de copier dans le presse-papiers.",
    copiedWithoutLink: "Copié, mais sans le lien complet.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Rejoins ${spaceName} sur Yappers !`,
        `Ouvre Yappers, choisis « ${joinLabel} » et colle ce code : ${code}`,
        ...(link === null ? [] : ["Tu préfères un lien ? Colle ceci au même endroit :", link]),
      ].join("\n"),
    showLink: "Lien complet",
    hideLink: "Masquer le lien complet",
    linkLabel: "Lien complet",
    linkPreparing: "Création du lien…",
    qr: (code: string) => `QR pour ${code}`,
    revoke: "Révoquer le code",
    revokeTitle: "Révoquer ce code d'invitation ?",
    revokeDetail: "Il ne permet plus à personne de rejoindre. Tu peux en créer un nouveau.",
    revokeConfirm: "Révoquer le code",
    revoked: "Code révoqué.",
    newCode: "Nouveau code",
    expiredNotice: "Ce code a expiré.",
    shortCodeLabel: "Code court",
    lookupCodeLabel: "Code YAPPERS",
    shareLinkLabel: "Lien",
    lifetimeLabel: "Le code court fonctionne",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 jour";
        case "week":
          return "7 jours";
        case "month":
          return "30 jours";
        case "never":
          return "N’expire jamais";
      }
    },
    neverWarning: "Un code qui n’expire jamais peut être deviné ou diffusé avec le temps.",
    neverTipLabel: "Pourquoi un code sans expiration est plus risqué",
    neverTip: "Un code qui n’expire jamais peut être deviné ou diffusé avec le temps, ce qui peut amener des demandes d’adhésion indésirables. Tu peux le renouveler à tout moment, et activer l’approbation des arrivées tient les inconnus à l’écart.",
    approvalHint: "Active l’approbation des arrivées dans les réglages du Space pour tenir les inconnus à l’écart.",
    rotate: "Renouveler le code",
    rotateTitle: "Renouveler le code court ?",
    rotateDetail: "Tu obtiens un nouveau code court et l’ancien cesse de fonctionner pour les nouvelles recherches. Les personnes qui l’ont déjà utilisé ne sont écartées qu’en révoquant le code (Révoquer le code). Le code YAPPERS et le lien complet continuent de fonctionner.",
    rotateConfirm: "Renouveler le code",
    lifetimeTitle: "Changer la durée du code court ?",
    lifetimeDetail: "Cela crée un nouveau code court et l’actuel cesse de fonctionner. Le code YAPPERS et le lien complet continuent de fonctionner.",
    lifetimeConfirm: "Créer un nouveau code",
    shortEnded: "Le code court a expiré. Le code YAPPERS et le lien fonctionnent toujours.",
    newShortCode: "Nouveau code court",
  },

  // Invites you sent, under the Friends tab.
  sent: {
    heading: "Invitations envoyées",
    loading: "Lecture des invitations envoyées…",
    none: "Aucune invitation envoyée pour ce Space pour l'instant.",
    unavailable: "Tes invitations ne peuvent pas être lues pour l'instant.",
    partial: "Certaines invitations n'ont pas pu être lues et peuvent manquer.",
    partialMore: "Affichage des invitations lues jusqu'ici. D'anciennes peuvent suivre.",
    more: "Chercher plus",
    someone: "Quelqu'un",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Pas encore utilisée.";
        case "used":
          return "Utilisée pour rejoindre.";
        case "revoked":
          return "Révoquée.";
        case "expired":
          return "Expirée.";
        case "unusable":
          return "Plus utilisable.";
        case "held":
          return "Pas en vigueur ici.";
        case "unknown":
          return "Pas encore vérifiée.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Message en cours d'envoi…";
        case "queued":
          return "Message en file sur cet appareil.";
        case "delivered":
          return "Message livré.";
        case "failed":
          return "Message non envoyé.";
        case "unknown":
          return "Livraison inconnue.";
      }
    },
    copy: "Copier le code",
    copyLabel: (name: string) => `Copier le code pour ${name}`,
    copyLabelSomeone: "Copier le code pour une personne",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Rejoins ${spaceName} sur Yappers ! Ce code est fait rien que pour toi.`,
        `Ouvre Yappers, choisis « ${joinLabel} » et tape-le : ${code}`,
      ].join("\n"),
    revoke: "Révoquer",
    revokeLabel: (name: string) => `Révoquer l'invitation pour ${name}`,
    revokeLabelSomeone: "Révoquer cette invitation",
    revokeTitle: (name: string) => `Révoquer l'invitation pour ${name} ?`,
    revokeTitleSomeone: "Révoquer cette invitation ?",
    revokeDetail:
      "L'invitation et ses codes cessent de fonctionner.",
    revokeConfirm: "Révoquer l'invitation",
  },
} as const;
