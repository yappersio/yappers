import { commandErrorMessage } from "../../commandErrors";
export const messagesMessages = {
  mobileNameUnavailable: "Nom indisponible",
  // Direct-message navigation.
  navLabel: "Messages",
  directMessages: "Messages privés",
  searchPeople: "Rechercher des personnes",
  goToPeople: "Aller à Personnes",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Apparence",
  appearanceClose: "Fermer l'apparence",
  appearanceDefaultsTarget: "Réglages par défaut des messages",
  appearanceChatTarget: "Cette conversation",
  appearanceGroupMessages: "Messages",
  appearanceGroupBackground: "Arrière-plan",
  appearanceBackgroundFill: "Remplissage",
  appearanceBackgroundNone: "Aucun",
  appearanceBackgroundAccent: "Accent",
  appearanceManagedImage: "Ton image",
  appearanceIncomingBubble: "Ses messages",
  appearanceOutgoingBubble: "Tes messages",
  appearanceBubbleRadius: "Rayon des bulles",
  appearanceNeutral: "Bulle simple",
  appearanceSoft: "Bulle douce",
  appearanceAccent: "Bulle accent",
  appearanceUndo: "Annuler",
  appearanceOpen: "Apparence de la conversation",
  appearanceImportBackground: "Choisir une image",
  appearanceChooseBackground: "JPEG, PNG ou WebP. Elle reste sur cet appareil.",
  appearanceImportingBackground: "Préparation de l'image…",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Choisis une image JPEG, PNG ou WebP.";
      case "source-too-large":
        return "Cette image est trop grande.";
      case "decode-timeout":
        return "Cette image a mis trop de temps à s'ouvrir.";
      case "dimensions-too-large":
        return "Cette image a trop de pixels en largeur ou en hauteur.";
      case "output-too-large":
        return "Cette image est encore trop grande après optimisation.";
      case "storage-failed":
        return "Impossible d'enregistrer l'image sur cet appareil.";
      case "decode-failed":
        return "Impossible d'ouvrir cette image.";
    }
  },
  appearanceImageFit: "Cadrage de l'image",
  appearanceImageCover: "Remplir",
  appearanceImageContain: "Ajuster",
  appearanceImagePositionX: "Position horizontale",
  appearanceImagePositionY: "Position verticale",
  appearanceImageDim: "Assombrissement",
  appearanceImageBlur: "Flou",
  appearanceImageTint: "Teinte",
  appearanceImageTintNone: "Aucune",
  appearanceImageTintDark: "Sombre",
  appearanceImageTintLight: "Clair",
  appearanceBackgroundUnavailable:
    "Cette image d'arrière-plan est manquante ou illisible.",
  appearanceRemoveBackground: "Retirer l'arrière-plan",
  pixels: (value: string) => `${value} px`,

  // The classic view.
  choosePerson: "Choisis quelqu'un à qui parler",
  openConversationShort: "Ouvrir la conversation",
  noAcceptedPeopleTitle: "Aucun ami pour l'instant",
  noAcceptedPeople:
    "Une fois que tu es ami avec quelqu'un, écris-lui ici.",
  conversationWith: (name: string) => `Conversation avec ${name}`,
  conversationActions: (name: string) => `Conversation avec ${name} : plus d'actions`,
  openProfile: (name: string) => `Profil de ${name}`,
  conversationStartDivider: "Début de la conversation sur cet appareil",
  conversationStartEmpty:
    "Dis bonjour.",

  // Timeline.
  timelineLabel: (name: string) => `Messages avec ${name}`,
  loadingHistory: "Chargement de la conversation…",
  loadingOlder: "Chargement des messages plus anciens…",
  retryOlder: "Réessayer",
  olderFailed: (code: string) =>
    commandErrorMessage("fr", code, "messages.olderFailed"),
  historyFailedTitle: "Impossible de charger cette conversation",
  historyFailed: (code: string) =>
    commandErrorMessage("fr", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("fr", code, "messages.historyRefreshFailed"),
  retryHistory: "Réessayer",
  historySyncing: (percent: string) => `Synchronisation de l'historique depuis tes autres appareils… ${percent}`,
  today: "Aujourd'hui",
  yesterday: "Hier",
  newMessagesDivider: "Nouveaux messages",
  needsNewerVersion: "Mets Yappers à jour pour voir ce message",
  unreadableMessage: "Ce message est illisible",
  jumpToNew: (count: number) => {
    if (count === 0) return "Aller au plus récent";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} nouveau message` : `${count} nouveaux messages`;
  },
  newMessageAnnouncement: (name: string, text: string) => `${name} : ${text}`,
  authorYou: "Toi",
  messageActions: "Actions du message",
  copyText: "Copier le texte",
  copied: "Copié",
  copyFailed: "Impossible de copier dans le presse-papiers.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Modifier le message",
  deleteMessage: "Supprimer le message",
  editedMarker: "(modifié)",
  saveEdit: "Enregistrer",
  cancelEdit: "Annuler",
  editFailed: "Impossible d'enregistrer la modification",
  deleteMessageTitle: "Supprimer ce message ?",
  deleteMessageDetail:
    "Il est retiré pour tout le monde. Une appli modifiée pourrait en garder une copie.",
  changeError: (code: string) => commandErrorMessage("fr", code, "messages.changeError"),

  reactionFailed: "Impossible de changer la réaction",
  pinMessage: "Épingler le message",
  unpinMessage: "Désépingler le message",
  pinnedMarker: "Épinglé",
  pinnedOpen: "Messages épinglés",
  pinnedClose: "Fermer les messages épinglés",
  pinnedEmpty: "Aucun message épinglé dans cette conversation pour l'instant.",
  pinnedLoading: "Chargement des messages épinglés…",
  pinnedErrorTitle: "Impossible de charger les messages épinglés",
  pinnedMore: "Afficher plus",
  pinTimeline: (name: string) => `${name} a épinglé un message`,
  pinFailed: "Impossible d'épingler le message",
  unpinFailed: "Impossible de désépingler le message",
  reactionError: (code: string) => commandErrorMessage("fr", code, "messages.reactionError"),

  // Composer.
  pokes: {
    action: "Envoyer un pic",
    menu: (name: string) => `Actions de pic pour ${name}`,
    mute: "Ne pas accepter les pics de cette personne",
    unmute: "Accepter les pics de cette personne",
    received: (name: string) => `👋 ${name} t'a envoyé un pic`,
    peerOff: (name: string) => `${name} n'accepte pas les pics`,
    unreachable: "Impossible de joindre son appareil pour envoyer le poke.",
    offline: "Hors ligne",
    muted: (name: string) => `Tu n'acceptes pas les pics de ${name}`,
    wait: (seconds: number) => `Attends ${seconds} s`,
    unavailable: "Les pics ne sont pas disponibles ici",
    selfOff: "Active « Recevoir des pokes » pour piquer les amis qui l’ont aussi activé.",
  },

  composerPlaceholder: (name: string) => `Écrire à ${name}`,
  mobileComposerPlaceholder: "Message…",
  composerLabel: (name: string) => `Message pour ${name}`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Ce message est trop long. Raccourcis-le pour l'envoyer.",
  send: "Envoyer",
  sending: "Envoi…",
  sent: "Envoyé",
  retrySend: "Envoyer à nouveau",
  resendNeedsFiles: "Envoyer à nouveau (choisis à nouveau les fichiers pour les renvoyer)",
  discardMessage: "Abandonner",
  sendFailed: (code: string) => commandErrorMessage("fr", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "En attente d'envoi";
      case "sending":
        return "Envoi";
      case "notSent":
        return "Non envoyé";
      case "sent":
        return "Envoyé";
      case "delivered":
        return "Livré";
      case "read":
        return "Lu";
      case "notDelivered":
        return "Non livré";
      case "unknown":
        return "Livraison inconnue";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Part après les messages qui le précèdent.";
      case "sending":
        return "Envoi de ton message.";
      case "notSent":
        return "Il n'a pas été enregistré. Réessaie ou abandonne-le.";
      case "sent":
        return "Envoyé depuis ton compte ; aucun reçu sur cet appareil.";
      case "delivered":
        return "Un de ses appareils a confirmé son arrivée.";
      case "read":
        return "L'autre personne a lu ce message.";
      case "notDelivered":
        return "La livraison s'est arrêtée. Le message reste sur cet appareil.";
      case "unknown":
        return "L'état de livraison n'a pas pu être entièrement actualisé.";
    }
  },
  // #33: the read of the conversation's message history failed, not delivery.
  deliveryRefreshFailed: (time: string) => `Impossible de charger les détails des messages · dernière tentative ${time}`,
  deliveryRefreshRetrying: "Chargement des détails des messages…",
  retryDeliveryFacts: "Réessayer",
  retryDelivery: "Relancer la livraison",
  retryRequested: "Nouvelle tentative demandée.",
  retryFailedTitle: "La nouvelle tentative n'a pas démarré",
  cancelDelivery: "Annuler la livraison",
  cancelDeliveryTitle: "Annuler cette livraison ?",
  cancelDeliveryDetail: (name: string) =>
    `Arrête les tentatives vers ${name}. Le message reste ici.`,
  keepDelivery: "Continuer d'essayer",
  cancelRequested: "Envoi annulé.",
  cancelNothingTitle: "Rien à annuler",
  cancelNothingDetail: "Cette livraison était déjà terminée.",
  cancelNoLongerNeeded: "Cette livraison est déjà terminée ; rien à annuler.",
  cancelFailedTitle: "L'annulation n'a pas fonctionné",
  diagnosticCode: (code: string) => `Code de diagnostic : ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profil",
  profileAdvanced: "Avancé",
  profileUnavailable: "Profil indisponible",
  profileUnavailableDetail:
    "Ce n'est plus ton ami, son profil est donc masqué.",
  profileAbout: "À propos",
  profileGroupTrust: "Confiance",
  profileGroupHistory: "Historique",
  profileGroupFriendship: "Amitié",
  localControls: "Sur cet appareil",
  localControlsDetail:
    "Chacun de tes appareils garde son propre historique.",
  clearThisDeviceEllipsis: "Effacer sur cet appareil…",
  clearThisDeviceTitle: "Effacer la copie de cet appareil ?",
  clearThisDeviceDetail: (name: string) =>
    `Ta conversation avec ${name} est retirée de cet appareil. C'est irréversible.`,
  clearThisDeviceBoundary:
    "Sa copie et tes autres appareils gardent la conversation.",
  clearConfirmWord: "effacer",
  clearConfirmPrompt: (word: string) => `Tape « ${word} » pour confirmer`,
  confirmClearThisDevice: "Effacer de l'appareil",
  blockEllipsis: "Bloquer…",
  blockPerson: "Bloquer",
  blockTitle: (name: string) => `Bloquer ${name} ?`,
  blockDetail:
    "Cette personne ne pourra plus t'écrire ni voir les changements de ton profil. Débloque à tout moment dans Personnes.",
  // #37: a message's info (when it was sent and when this device received it), and this device's clock.
  messageInfo: "Infos du message",
  messageSentAt: "Envoyé",
  messageReceivedAt: "Reçu",
  messageSource: "Source",
  messageInfoClockNote: "Envoyé est l'heure de l'auteur ; Reçu est celle de cet appareil.",
  clockOff: (amount: string, behind: boolean) => (behind ? `L'horloge de cet appareil retarde d'environ ${amount}` : `L'horloge de cet appareil avance d'environ ${amount}`),
  clockOffDetail: "Les messages utilisent l'heure du serveur entre-temps, pour que leur ordre reste correct.",
  clockOffUncorrected: (amount: string) => `Les messages portent l'heure de cet appareil, décalée d'environ ${amount}. Règle l'heure correcte.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} s` : unit === "minute" ? `${value} min` : `${value} h`,
  clockHowToFix: "Comment corriger",
  clockOpenSettings: "Ouvrir les réglages de date et d'heure",
  clockFixTitle: "Corriger l'horloge de cet appareil",
  clockFixLead: "Active la date et l'heure automatiques :",
  clockFixSteps: {
    windows: "Réglages > Heure et langue > Date et heure : active Régler l'heure automatiquement, puis appuie sur Synchroniser maintenant.",
    macos: "Réglages Système > Général > Date et heure : active Régler la date et l'heure automatiquement.",
    linux: "Dans un terminal, lance timedatectl set-ntp true.",
    android: "Réglages > Système > Date et heure : active Régler l'heure automatiquement.",
    ios: "Réglages > Général > Date et heure : active Réglage automatique.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Demander l'historique",
    tipLabel: "À propos de la demande d'historique",
    tip: (name: string) =>
      `Des conversations manquent sur cet appareil ? Demande sa copie à ${name}. La personne accepte une fois, et les messages choisis apparaissent ici. Les photos et les fichiers se chargent quand tu les ouvres.`,
    rangeLegend: "Jusqu'où remonter",
    range7: "7 derniers jours",
    range30: "30 derniers jours",
    range90: "90 derniers jours",
    rangeAll: "Tout",
    rangeDays: (days: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(days);
      return plural === "one" ? `${days} dernier jour` : `${days} derniers jours`;
    },
    chooseLine: (name: string) => `${name} approuve une fois de son côté.`,
    ask: (name: string) => `Demander à ${name}`,
    waiting: (name: string) => `En attente de ${name}`,
    getting: (done: number, total: number | null) => {
      if (total !== null) return `${done} sur environ ${total} messages`;
      const plural = new Intl.PluralRules("fr-FR").select(done);
      return plural === "one" ? `${done} message jusqu'ici` : `${done} messages jusqu'ici`;
    },
    done: "Historique ajouté",
    doneButton: "Terminé",
    ended: "Certains messages ne sont pas arrivés",
    noAnswer: "Pas encore de réponse",
    askAgain: "Redemander",
    stop: "Arrêter",
    stateAsked: "Demandé",
    stateGetting: "Réception des messages",
    stateAdded: "Ajouté",
    restoreHint: "Les anciens messages ne sont pas sur cet appareil",
    restoreAction: "Demander l'historique",
    dismiss: "Ignorer",
    messageInfo: (name: string) => `Depuis la copie de ${name}`,
    restoredMarker: (name: string) => `(restauré depuis la copie de ${name})`,
    restoredTip: (name: string) => `Ce message est revenu de la copie de ${name} après une restauration. Les modifications que vous avez faites ensuite peuvent manquer.`,
    bellRow: (name: string, range: string) => `${name} demande ton historique de conversation · ${range}`,
    deviceLine: (time: string) => `Demandé depuis un appareil ajouté il y a ${time}`,
    cardSend: "Envoyer",
    cardDecline: "Refuser",
    confirmTitle: "Envoyer ton historique de conversation ?",
    confirmText: (name: string, range: string) =>
      `${name} reçoit ta copie de cette conversation (${range}). Accepte seulement si tu es sûr que c'est bien cette personne.`,
    confirmSend: "Envoyer",
    sending: "Envoi de l'historique",
    sent: "Historique envoyé",
    securityBell: (name: string, device: string) =>
      `L'historique avec ${name} a été demandé sur ${device}`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("fr", code, "messages.controlFailed"),
} as const;
