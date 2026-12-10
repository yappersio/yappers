export const inboxMessages = {
  buddyNotificationBody: "L'ajouter aussi ?",
  unread: "Non lu",
  approved: "Approuvé",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Notifications",
  empty: "Aucune nouvelle notification",
  markAll: "Tout marquer comme lu",
  markUnread: "Marquer comme non lu",
  remove: "Retirer la notification",
  read: "Marquer comme lu",
  today: "Aujourd'hui",
  earlier: "Plus tôt",
  older: "Plus anciennes",
  allNotifications: "Toutes les notifications",
  accept: "Accepter",
  decline: "Refuser",
  approve: "Approuver",
  call: "Rappeler",
  videoCall: "Rappeler en vidéo",
  recheck: "Revérifier",
  open: "Ouvrir",
  now: "Maintenant",
  always: "Toujours activé",
  categories: "Catégories de notifications",
  reactions: "Réactions à mes messages",
  voice: "Activité vocale de tes amis",
  inviteBackground: "Garde Messages activé pour recevoir les invitations quand l'appli est fermée.",
  failed: "Impossible de terminer. Réessaie.",
  storage: "Impossible d'enregistrer les notifications sur cet appareil",
  delivery: "Journal de livraison",
  diagnostics: "Diagnostics",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Amis",
        spaces: "Spaces",
        messages: "Messages",
        calls: "Appels",
        security: "Sécurité",
        backup: "Sauvegardes",
        files: "Fichiers",
        app: "Appli",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Accepté",
        declined: "Refusé",
        handled: "Traité ailleurs",
        read: "Lu",
        returned: "Rappelé",
        joined: "Space ouvert",
        added: "Ajouté",
        verified: "Vérifié",
        gone: "Plus en attente",
        dismissed: "Pas maintenant",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Signalement reçu",
  friendRequest: (a: string) => `${a} veut être ton ami`,
  friendAccepted: (a: string) => `${a} est maintenant ton ami`,
  messageRequest: (a: string) => `${a} t'a envoyé une demande de message`,
  joinRequest: (a: string) => `${a} veut rejoindre`,
  joinApproved: "Ta demande d'adhésion a été approuvée",
  joinDeclined: "Ta demande d'adhésion a été refusée",
  spaceInvite: (a: string) => `${a} t'a invité`,
  roleChanged: "Ton rôle dans le Space a changé",
  ownershipOffered: (a: string) => (a ? `${a} t'a proposé la propriété` : "On t'a proposé la propriété"),
  spaceRemoved: "Ton accès au Space s'est terminé",
  mention: (a: string, n: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(n);
    return plural === "one" ? `${a} t'a mentionné` : `${n} nouvelles mentions`;
  },
  reply: (a: string, n: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(n);
    return plural === "one" ? `${a} t'a répondu` : `${n} nouvelles réponses`;
  },
  roleMention: (a: string, n: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(n);
    return plural === "one" ? `${a} a mentionné ton groupe` : `${n} nouvelles mentions de groupe`;
  },
  directMessage: (a: string, n: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(n);
    return plural === "one" ? `${a} a envoyé un message` : `${a} : ${n} nouveaux messages`;
  },
  channelMessage: (a: string) => `${a} a publié dans le salon`,
  reaction: (a: string) => (a ? `${a} a réagi à ton message` : "Une nouvelle réaction à ton message"),
  missedCall: (a: string) => `${a} : appel manqué`,
  missedVideoCall: (a: string) => `${a} : appel vidéo manqué`,
  voiceActivity: (a: string) => `${a} est en vocal`,
  screenShare: (a: string) => `${a} partage son écran`,
  historyRequest: (a: string) => `${a} demande ton historique de conversation`,
  historyRequestedElsewhere: (a: string) => `L'historique avec ${a} a été demandé ailleurs`,
  deviceAdded: "Un nouvel appareil a été ajouté à ton compte",
  deviceRemoved: "Un appareil a été retiré de ton compte",
  accountRestored: "Ton compte a été restauré sur un nouvel appareil",
  buddyPicked: (a: string) => `${a} t'a ajouté comme ami de confiance`,
  backupStale: "Revérifie ta sauvegarde",
  backupFound: "La sauvegarde de ton compte a été trouvée",
  downloadComplete: "Téléchargement terminé",
  downloadFailed: "Échec du téléchargement",
  updateAvailable: "Une mise à jour est prête",
  deliveryDegraded: "La livraison aux amis hors ligne peut être retardée",
  oldDataReminder: "Tes anciennes données sont encore sur cet appareil",
};
export const backupBuddyMessages = {
  title: "Ami de confiance",
  action: (name: string) => `Ajouter ${name} comme ami de confiance`,
  actionShort: "Ajouter comme ami de confiance",
  manage: "Réglages de l'ami de confiance",
  stop: "Retirer",
  benefit:
    "Tu gardes la sauvegarde chiffrée de ton ami, et il garde la tienne ; chacun peut restaurer depuis l'autre.",
  enable: "Les sauvegardes entre amis seront aussi activées.",
  stopTitle: "Retirer l'ami de confiance",
  stopDescription: "Cet ami ne sera plus un ami de confiance.",
  done: "Ami de confiance ajouté",
  stopped: "Ami de confiance retiré",
  alreadyKnown: "Ce changement était déjà en place.",
  stale: "Une déclaration de confiance plus récente est déjà en vigueur. Actualise et réessaie.",
  states: {
    none: (name: string) => `${name} n'est pas encore un ami de confiance`,
    requested: (name: string) => `${name} t'a demandé d'être amis de confiance`,
    trusted: (name: string) => `En attente que ${name} te fasse confiance en retour`,
    mutual: (name: string) => `${name} gardera ta sauvegarde ; pas encore vérifiée`,
    verified: (name: string) => `${name} garde ta sauvegarde, vérifiée`,
  },
  addBack: "L'ajouter en retour",
  tagWaiting: "En attente de l'autre",
  tag: "De confiance",
  protectedBy: (names: string) => `Protégé par ${names}`,
  youProtect: (names: string) => `Tu protèges ${names}`,
  nudge: "Sauvegarde avec un ami",
  nudgeAction: "Configurer",
  notFriend: "Devenez d'abord amis",
  failed: "Impossible de mettre à jour ton ami de confiance. Réessaie.",
};
