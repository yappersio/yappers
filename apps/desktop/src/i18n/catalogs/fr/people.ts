import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "En attente de la vérification de l'ami restauré.",
  unnamedFriend: (tag: string) => `Ami ${tag}`,
  unnamedPerson: (tag: string) => `Personne ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "Un compte automatisé. Il lit et envoie des messages ici comme un membre.",
  aiBadge: "IA",
  aiBadgeLabel: "Piloté par une IA",
  aiBadgeHelp: "Un modèle d'IA pilote ce bot. Ce que le bot peut lire ici peut être envoyé à l'entreprise qui exploite le modèle. Un propriétaire ou un Admin de l'Espace l'a autorisé et peut l'arrêter.",
  title: "Personnes",
  addFriend: "Ajouter une personne",
  friendInvite: "Invitation d'ami",
  prepareFriendInvite: "Réessayer l'invitation d'ami",
  friendInviteUnavailable: "L'invitation d'ami n'a pas pu être préparée.",
  friendInvitePreparing: "Préparation de l'invitation d'ami…",
  showFriendInviteQr: "Afficher le QR",
  search: "Rechercher des personnes",
  searchResults: "Résultats de recherche de personnes",
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} résultat` : `${count} résultats`;
  },
  actions: "Actions",
  addUsingFriendInvite: "Ajouter avec cette invitation",
  pending: "En attente",
  accepted: "Amis",
  incomingRequestCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} demande reçue` : `${count} demandes reçues`;
  },
  ignored: "Ignorées",
  blocked: "Bloqués",
  accept: "Accepter",
  ignore: "Ignorer",
  block: "Bloquer",
  blockEllipsis: "Bloquer…",
  message: "Message",
  messagePerson: (name: string) => `Écrire à ${name}`,
  acceptPerson: (name: string) => `Accepter ${name}`,
  blockPerson: (name: string) => `Bloquer ${name}`,
  moreActions: (name: string) => `Plus d'actions pour ${name}`,
  blockContactTitle: "Bloquer la personne",
  blockContactDetail: (name: string) =>
    `Bloquer ${name} ? Ses demandes et messages seront refusés. Dans un Space partagé, cette personne peut encore voir tes messages et t'entendre via d'autres membres.`,
  blockContactBoundary:
    "Ton historique de messages ici reste.",
  unblock: "Débloquer",
  blockMemberTitle: (name: string) => `Bloquer ${name} ?`,
  blockMemberDetail:
    "Ses messages sont repliés, tu ne l'entendras plus, et toute amitié se termine. La personne n'est pas prévenue. Dans un Space partagé, elle peut encore voir tes messages et t'entendre via d'autres membres.",
  blockMemberAlready: "Cette personne est déjà bloquée.",
  unblockPerson: (name: string) => `Débloquer ${name}`,
  unblockTitle: (name: string) => `Débloquer ${name} ?`,
  unblockDetail: "Ton amitié ne reprendra pas ; tu peux envoyer une nouvelle demande.",
  unblockNotBlocked: "Cette personne n'est plus bloquée.",
  removeIgnored: "Retirer",
  removeIgnoredPerson: (name: string) => `Retirer la demande de ${name}`,
  removeIgnoredTitle: "Retirer cette demande ?",
  removeIgnoredDetail: (name: string) => `${name} pourra envoyer une nouvelle demande plus tard.`,
  removeIgnoredGone: "Cette demande n'est plus ignorée.",
  removeFriend: "Retirer l'ami",
  removeFriendTitle: (name: string) => `Retirer ${name} ?`,
  removeFriendDetail:
    "Ton amitié prend fin. L'un ou l'autre peut envoyer une nouvelle demande.",
  removeFriendNotFriend: "Cette personne n'est plus ton ami.",
  relationshipError: (code: string) =>
    commandErrorMessage("fr", code, "people.relationshipError"),
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "Aucun ami pour l'instant",
  emptyAcceptedDetail: "Partage ton code d'ami, ou ajoute quelqu'un avec le sien.",
  /** Between your own code and the field for a friend's, on the empty friends list. */
  emptyAcceptedOr: "OU",
  emptyPendingTitle: "Aucune demande",
  emptyPendingDetail: "Les demandes d'ami que tu envoies ou reçois attendent ici.",
  emptyIgnoredTitle: "Personne d'ignoré",
  emptyIgnoredDetail: "Les demandes que tu ignores attendent ici, à l'écart.",
  emptyBlockedTitle: "Personne de bloqué",
  emptyBlockedDetail: "Les personnes que tu bloques ne peuvent plus t'écrire ni envoyer de demandes.",
  noSearchResults: "Aucune personne correspondante dans ce groupe.",
  profileRequiredForRequest:
    "Configure un profil de compte avant d'envoyer une demande d'ami.",
  requestNotice: {
    queued: {
      title: "Demande pas encore envoyée",
      detail: "Elle partira quand tu seras en ligne. Garde Yappers ouvert.",
    },
    retry_later: {
      title: "Cette personne ne peut pas recevoir de demandes maintenant",
      detail: "Yappers renverra la tienne plus tard.",
    },
  },
  sendRequest: "Envoyer la demande",
  requestSent: "Demande envoyée",
  askForFriendCode: "Demande-lui son code d'ami",
  sendingRequest: "Envoi…",
  preparingRequest: "Préparation de la demande…",
  requestSources: {
    groupTitle: "Demandes d'ami",
    withCode: "Les personnes qui ont mon code",
    withCodeDescription: "Toutes les personnes à qui tu as donné ton code, ton lien ou ton QR.",
    fromSpaces: "Les membres des Spaces en commun",
    fromSpacesDescription: "Toutes les personnes d'un de tes Spaces.",
    loadFailed: "Impossible de lire ce réglage.",
    saveFailed: "Ce changement n'a pas été enregistré.",
  },
  aboutLabel: "À propos",
  zoomPhoto: "Agrandir la photo de profil",
  identity: {
    fieldLabel: "Compte",
    copyCode: (code: string) => `Code de compte ${code}, copier le code complet`,
    fullCode: "Code complet",
    copied: "Code de compte complet copié",
    copyFailed: "Impossible de copier le code du compte",
    hintsLabel: "Ce que tu sais",
    friend: "Ton ami",
    blocked: "Tu as bloqué cette personne",
    ownLink: "Ton lien d'invitation",
    memberLink: "Lien d'invitation de",
    unnamedLink: "Le lien d'invitation d'un membre",
    sharedSpaces: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Space en commun" : "Spaces en commun";
    },
    bannedBefore: "Déjà banni ici",
    removedBefore: "Déjà retiré d'ici",
    noteLabel: "Sa note",
    notFriendLabel: (name: string) => `Autre compte — même nom que ton ami ${name}`,
    sameNameMember: "Même nom qu'un membre ici",
  },
  contextEmpty: "Choisis une personne pour voir son profil ici.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "En attente de vérification";
      case "pending":
        return "En attente";
      case "accepted":
        return "Ami";
      case "ignored":
        return "Ignoré";
      case "blocked":
        return "Bloqué";
    }
  },
  error: (code: string): string => commandErrorMessage("fr", code, "people.error"),
} as const;
