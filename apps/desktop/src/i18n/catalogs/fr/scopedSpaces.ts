import { commandErrorMessage } from "../../commandErrors";
// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-d): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, categories/channel ordering, per-channel
// search and message attachments, (plan slice S36a) kick, ban, unban and
// leave, (plan slice S36b) roles and the Admin class, and (plan slice S36c)
// private, read-only and announcement channels and a channel's access
// list. It replaced the
// legacy room-protocol `spaces.ts` catalog at the S7b2e cutover.
//
// `errorMessage` covers every `ScopedErrorCode` (`bridge/scopedValidation.ts`)
// plus a closed set of purely local client-side validation codes no backend
// command ever returns (`scoped_avatar_*`, synthesized by
// `ScopedSpaceAvatarEditor.tsx` before it ever calls the bridge) -- not typed
// against that narrower union so both families share one switch instead of
// two error-rendering paths. S7b2d adds the legacy picker/selection codes
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` (reused as-is for the scoped
// composer, see `ScopedComposer.tsx`'s own doc) can return -- every code
// `state/attachment_selections.rs`'s own `map_attachment_selection_error` and
// `pick_space_attachments`'s/`discard_space_attachment_selection`'s/
// `remove_space_attachment_selection_file`'s own direct arms in
// `commands.rs` produce -- plus `space_authority_unavailable`,
// `state_unavailable`, `backend_unavailable` and `device_unlock_failed`,
// each independently reachable from those same calls or from the new
// `scoped_send_attachments`/`scoped_fetch_attachment`/
// `scoped_export_attachment` commands (see `scopedAttachmentsBridge.ts`'s
// own doc for why the latter three also surface the broader legacy codes,
// not only the closed `ScopedErrorCode` set). The device-unlock guard every
// scoped command runs can also return the `platform_vault_*` codes, which
// keep the shared actionable copy from `feedback.ts`.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";




export const scopedSpacesMessages = {
  relays: {
    title: "Serveurs relais du Space",
    priority: "Tes propres réglages de connexion passent en premier.",
    change: "Changer", view: "Voir",
    server: (position: number) => `Serveur ${position}`,
    connected: "Connecté",
    connecting: "Connexion",
    unreachable: "Injoignable",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Serveurs relais du Space mis à jour.",
    none: "Aucun relais défini pour ce Space.",
    invalid: "Saisis jusqu'à trois adresses HTTPS de serveurs différentes, sans chemin.",
    clearTitle: "Effacer les relais du Space ?",
    clearDescription: "Seules les préférences de serveur de ce Space seront effacées.",
    // R7-4: a device-local switch; privacy mode uses a Space's own relays only once it is on.
    trust: "Faire confiance au relais de ce Space",
    trustHint: "Peut rendre ce Space plus rapide. Il fonctionne aussi sans.",
    trustChanged: "Le relais de ce Space a changé. Lui faire confiance à nouveau ?",
    trustFailed: "Ton choix n'a pas été enregistré. Réessaie.",
  },
  railTitle: "Spaces",
  railLoading: "Chargement des Spaces…",
  railEmptyTitle: "Aucun Space pour l'instant",
  railEmptyDescription:
    "Crée un Space pour commencer à discuter avec les personnes que tu invites.",
  railErrorTitle: "Spaces indisponibles",
  ownerBadge: "Propriétaire",

  dashboardTitle: "Tes Spaces",
  dashboardSort: "Trier les Spaces",
  dashboardSortActivity: "Activité récente",
  dashboardSortName: "Nom",
  dashboardSortUnread: "Non lus d'abord",
  dashboardSortDock: "Ordre du dock",
  dashboardNavSpaces: "Spaces par activité récente",
  dashboardUnreadTitle: "Non lus et mentions",
  dashboardVoiceTitle: "Vocal en direct",
  dashboardRecentTitle: "Salons récents",
  dashboardChannelsEmpty: "Aucun salon textuel disponible.",
  dashboardNoUnread: "Tu es à jour.",
  dashboardNoVoice: "Aucun salon vocal en direct.",
  dashboardLoading: "Chargement de l'activité des Spaces\u2026",
  dashboardRefreshFailed: "L'activité des Spaces n'a pas pu être actualisée.",
  directoryOverflowTitle: "Répertoire des Spaces plein",
  directoryOverflow: (count: number) =>
    `${count === 1 ? "1 Space n'apparaît pas" : `${count} Spaces n'apparaissent pas`} car le répertoire des Spaces du compte est plein. Quitte un Space pour faire de la place.`,
  dashboardUnknown: "Pas encore disponible",
  dashboardOnlineUnknown: "Nombre en ligne indisponible",
  dashboardNoActivity: "Activité récente indisponible",
  dashboardActivity: (when: string) => `Dernière activité ${when}`,
  dashboardMembers: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `${formatted} ${plural === "one" ? "membre" : "membres"}`;
  },
  dashboardOnline: (count: string) => `${count} en ligne`,
  dashboardMentions: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `${formatted} ${plural === "one" ? "mention" : "mentions"}`;
  },
  dashboardMentionsAtLeast: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `Au moins ${formatted} ${plural === "one" ? "mention" : "mentions"}`;
  },
  dashboardMentionsPartial: "Certaines mentions peuvent manquer.",
  dashboardChannelInSpace: (channel: string, space: string) => `${channel} dans ${space}`,
  dashboardVoicePeople:(count:number,formatted:string)=> {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `${formatted} ${plural === "one" ? "personne" : "personnes"}`;
  },
  dashboardVoiceEmpty:"Personne ici",
  dashboardPeopleMore: (count: string) => `+${count} de plus`,
  dashboardChannelsMore: (count: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
    return `+${count} ${plural === "one" ? "autre salon" : "autres salons"}`;
  },
  dashboardVoiceMore: (count: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(Number(count.replace(/\s/g, "")));
    return `+${count} ${plural === "one" ? "autre salon vocal" : "autres salons vocaux"}`;
  },

  createSpace: "Créer un Space",
  createSpaceDialogTitle: "Créer un Space",
  spaceNameLabel: "Nom du Space",
  spaceNameRequired: "Saisis un nom de Space.",

  sidebarLoading: "Chargement des salons…",
  sidebarErrorTitle: "Salons indisponibles",
  sidebarEmpty: "Crée un salon textuel ou vocal pour commencer.",
  uncategorisedChannels: "Salons",
  selectChannelPrompt: "Choisis un salon pour voir ses messages.",

  createChannel: "Créer un salon",
  createChannelDialogTitle: "Créer un salon",
  channelNameLabel: "Nom du salon",
  channelNameRequired: "Saisis un nom de salon.",

  create: "Créer",
  creating: "Création…",
  cancel: "Annuler",
  retry: "Réessayer",

  invalidLinkTitle: "Ce lien n'est pas valide.",
  invalidLinkDescription:
    "Ce Space ou ce salon n'est pas sur cet appareil.",
  backToSpaces: "Retour aux Spaces",

  timelineLoading: "Chargement des messages…",
  timelineErrorTitle: "Messages indisponibles",
  catchingUpLine: "Récupération de ce salon auprès des membres du Space.",
  timelineLabel: (channelName: string) => `Messages dans ${channelName}`,
  loadOlder: "Charger les messages plus anciens",
  loadingOlder: "Chargement des messages plus anciens…",
  loadingNewer: "Chargement des messages plus récents…",

  editedMarker: "(modifié)",
  arrivedAfterRemoval: "arrivé après le retrait",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Envoyé",
  messageDelivered: "Livré",
  deletedMessage: "Message supprimé",
  keyPendingMessage: "En attente de déverrouillage de ce message…",
  // #168: the (?) on the first message of a run of locked messages.
  keyPendingTipLabel: "À propos des messages verrouillés",
  keyPendingTipNote:
    "Récupération de la clé de ce message auprès des autres membres. Cela peut prendre quelques minutes ; il s'ouvrira tout seul.",
  contentPendingMessage: "Le contenu du message est encore en téléchargement…",
  malformedMessage: "Ce message n'a pas pu être affiché.",
  emptyMessageContent: "(aucun contenu)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Enregistrer…",
  attachmentSaving: "Enregistrement…",
  attachmentSaved: (destination: string) => `Enregistré dans ${destination}`,
  attachmentDownload: "Télécharger",
  attachmentPending: "En attente…",
  attachmentUnavailable: "Indisponible",
  attachmentWaitingHolder: "En attente qu'une personne qui a ce fichier se connecte",
  attachmentPaused: (received: string, total: string) => `En pause, ${received} sur ${total}`,
  attachmentRetrying: (received: string, total: string) => `Nouvelle tentative, ${received} sur ${total}`,
  attachmentRetryingShort: "Nouvelle tentative",
  attachmentRetry: "Réessayer",
  attachmentWaitSenderOffline: "L’expéditeur est hors ligne. Le téléchargement reprend à son retour",
  attachmentWaitNetworkOffline: "Tu es hors ligne. Il reprend quand tu es de nouveau en ligne",
  attachmentWaitNoHolder: "Personne détenant ce fichier n’a pu être joint. Nouvel essai automatique",
  attachmentRetryStillWaiting: "Toujours personne chez qui télécharger. Il continue d’essayer seul",
  attachmentRetryNothing: "Rien à réessayer : ce téléchargement n’est plus en attente",
  attachmentCancelWait: "Annuler le téléchargement",
  attachmentHeld: "En attente",
  attachmentNewcomerHeld: "Les fichiers de ce type venant de nouveaux membres sont retenus un moment",

  editMessage: "Modifier le message",
  deleteMessage: "Supprimer le message",
  saveEdit: "Enregistrer",
  cancelEdit: "Annuler la modification",
  deleting: "Suppression…",

  composerPlaceholder: (channelName: string) => `Écrire dans #${channelName}`,
  send: "Envoyer",
  sending: "Envoi…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Joindre des fichiers",

  unreadCount: (display: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(Number(display.replace(/\s/g, "")));
    return plural === "one" ? `${display} non lu` : `${display} non lus`;
  },

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Rechercher des messages",
  searchClose: "Fermer la recherche",
  searchQueryPlaceholder: (channelName: string) => `Rechercher dans #${channelName}`,
  searching: "Recherche…",
  searchPrompt: "Recherche dans les messages de ce salon.",
  searchResultsEmpty: (query: string) => `Aucun message ne correspond à « ${query} ».`,
  searchResultsErrorTitle: "Recherche indisponible",
  searchResultsLabel: (channelName: string) => `Résultats de recherche dans ${channelName}`,
  searchMore: "Plus de résultats",
  searchPrevious: "Résultats plus récents",
  searchLoadingMore: "Chargement de plus de résultats…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Saisis une recherche.";
      case "too_long":
        return "Cette recherche est trop longue.";
      case "control_characters":
        return "Retire les caractères spéciaux de la recherche.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Membres",
  memberPanelTitle: "Membres",
  memberPanelLoading: "Chargement des membres…",
  memberPanelErrorTitle: "Membres indisponibles",
  memberPanelEmpty: "Aucun membre pour l'instant.",
  closePanel: "Fermer le panneau",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `Actions sur le membre ${name}`,
  removeMember: "Retirer du Space",
  removeMemberTitle: (name: string) => `Retirer ${name} de ce Space ?`,
  removeMemberDetail:
    "Cette personne perd l'accès aux salons de ce Space. Une nouvelle invitation lui permet de revenir.",
  banMember: "Bannir",
  banMemberTitle: (name: string) => `Bannir ${name} ?`,
  banMemberDetail:
    "Cette personne perd l'accès et ne peut pas revenir tant que son bannissement n'est pas levé.",
  leaveSpace: "Quitter le Space",
  leaveSpaceTitle: "Quitter ce Space ?",
  leaveSpaceDetail: "Tu perds l'accès à ses salons. Seule une nouvelle invitation te permet de revenir.",
  leaveSpaceGone: "Tu n'es plus dans ce Space.",
  memberGone: (name: string) => `${name} n'est plus dans ce Space.`,
  bannedHeading: "Bannis",
  unbanMember: "Débannir",
  unbanMemberLabel: (name: string) => `Débannir ${name}`,
  // The banned page of Space settings > Moderation (0.0.1 test #93).
  bansSearchLabel: "Trouver une personne bannie",
  bansSearchPlaceholder: "Rechercher par nom",
  bansUnknownPerson: "Nom indisponible",
  bansEmpty: "Personne n'est banni.",
  bansNoMatch: "Aucune personne bannie ne porte ce nom.",
  bansLoading: "Chargement des personnes bannies",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `Banni ${date} par ${by}` : date !== null ? `Banni ${date}` : by !== null ? `Banni par ${by}` : "Banni",
  unbanTitle: (name: string) => `Débannir ${name} ?`,
  unbanDetail: "Cette personne peut revenir dans le Space avec une nouvelle invitation.",
  unbanned: (name: string) => `Le bannissement de ${name} a été levé.`,
  spaceDepartedNotice: (name: string) => `Tu n'es plus membre de ${name}.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Supprimer les messages récents",
  deleteRecentMessagesTitle: (name: string) => `Supprimer les messages de ${name} ?`,
  deleteRecentMessagesDetail:
    "Ils disparaissent pour tout le monde, avec leurs pièces jointes et réactions. C'est irréversible.",
  deleteMessagesConfirm: "Supprimer les messages",
  purgeWindowLabel: "Messages depuis",
  banPurgeLabel: "Supprimer aussi ses messages",
  purgeWindows: {
    none: "N'en supprimer aucun",
    hour: "Dernière heure",
    day: "Dernières 24 heures",
    week: "7 derniers jours",
    all: "Depuis toujours",
  },
  purgeCounting: "Comptage…",
  purgeCount: (count: number, formatted: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `Au moins ${formatted} ${plural === "one" ? "message" : "messages"} sur cet appareil.`;
  },
  modifiedClientNote: "Une appli modifiée pourrait garder des copies.",
  pruneHeading: "Anciens messages",
  pruneHint: "Supprime les anciens messages de tous les salons pour libérer de l'espace.",
  pruneOpen: "Supprimer les anciens messages…",
  pruneTitle: "Supprimer les anciens messages ?",
  pruneDetail:
    "Les messages plus anciens que cela disparaissent pour tout le monde, avec leurs pièces jointes. C'est irréversible.",
  pruneAgeLabel: "Plus anciens que",
  pruneAges: { month: "30 jours", quarter: "90 jours", half: "6 mois", year: "1 an" },
  pruneKeepPinned: "Garder les messages épinglés",
  pruneCount: (messages: string, attachments: string, oldest: string) => {
    const plural = new Intl.PluralRules("fr-FR");
    const messagesText = plural.select(Number(messages.replace(/\s/g, ""))) === "one"
      ? `${messages} message` : `${messages} messages`;
    const attachmentsText = plural.select(Number(attachments.replace(/\s/g, ""))) === "one"
      ? `${attachments} pièce jointe` : `${attachments} pièces jointes`;
    return `Au moins ${messagesText} et ${attachmentsText} sur cet appareil, le plus ancien datant de ${oldest}.`;
  },
  pruneNothing: "Rien d'aussi ancien sur cet appareil.",
  pruneTypePrompt: (space: string) => `Tape ${space} pour confirmer`,
  slowModeLabel: "Mode lent",
  slowModeHint: "Combien de temps les membres attendent entre deux messages.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Désactivé"
      : seconds < 60
        ? `${seconds} s`
        : seconds < 3_600
          ? `${seconds / 60} min`
          : `${seconds / 3_600} h`,
  newMemberWaitLabel: "Attente des nouveaux membres",
  newMemberWaitHint:
    "Combien de temps les nouveaux membres attendent avant de publier. Le premier jour limite aussi les liens, fichiers et mentions.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Désactivée" : `${minutes} minutes`),
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Non enregistré. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes} min ${String(seconds).padStart(2, "0")} s` : `${seconds} s`,
  composerTooFast: (wait: string) => `Tu envoies des messages trop vite. Attends ${wait}.`,
  composerSlowModeWait: (wait: string) => `Mode lent. Tu pourras renvoyer dans ${wait}.`,
  composerNewMemberWait: (wait: string) => `Les nouveaux membres attendent avant de publier : encore ${wait}.`,
  composerSlowModeOn: (interval: string) => `Mode lent : ${interval}`,
  // #56: a newcomer's first day in a Space with a new-member wait, said before a send.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} h` : `${left.value} min`),
  composerNewcomer: (left: string) => `Nouveau ici : les liens, fichiers et mentions supplémentaires se débloquent dans ${left}`,
  composerNewcomerLink: (left: string) => `Les liens se débloquent dans ${left}. Retire le lien pour envoyer.`,
  composerNewcomerMentions: (left: string) => `Jusqu'à 3 mentions pendant encore ${left}. Retires-en pour envoyer.`,
  attachNewcomer: (left: string) => `Les fichiers se débloquent dans ${left}`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Exclure temporairement",
  timeoutMemberTitle: (name: string) => `Exclure ${name} temporairement ?`,
  timeoutMemberDetail:
    "Cette personne ne peut pas envoyer de messages dans ce Space jusqu'à la fin. Tu peux y mettre fin plus tôt.",
  timeoutDurationLabel: "Durée",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 secondes";
      case 300_000:
        return "5 minutes";
      case 600_000:
        return "10 minutes";
      case 3_600_000:
        return "1 heure";
      case 86_400_000:
        return "1 jour";
      case 604_800_000:
        return "1 semaine";
      default:
        return `${Math.round(durationMs / 60_000)} minutes`;
    }
  },
  timeoutRemove: "Lever l'exclusion",
  timeoutRemoved: (name: string) => `${name} peut de nouveau envoyer des messages.`,
  timeoutFailed: (name: string) => `Impossible de modifier l'exclusion de ${name}`,
  memberTimedOut: (name: string) => `${name} est en exclusion temporaire.`,
  timedOutBadge: (left: string) => `Exclusion · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "j", hour: "h", minute: "min", second: "s" }[left.unit]}`,
  composerTimedOut: (until: string) => `Tu es en exclusion temporaire jusqu'à ${until}.`,
  composerOnboardingPending: "Termine l'accueil pour écrire",
  selectMembers: "Sélectionner des membres",
  selectMembersDone: "Terminer la sélection",
  selectionCount: (count: number) => (count === 1 ? "1 sélectionné" : `${count} sélectionnés`),
  selectMemberLabel: (name: string) => `Sélectionner ${name}`,
  massRemove: "Retirer",
  massRemoveTitle: (count: number) =>
    count === 1 ? "Retirer 1 membre de ce Space ?" : `Retirer ${count} membres de ce Space ?`,
  massBanTitle: (count: number) => (count === 1 ? "Bannir 1 membre ?" : `Bannir ${count} membres ?`),
  massRemoveConfirm: (count: number) => (count === 1 ? "Retirer 1 membre" : `Retirer ${count} membres`),
  massBanConfirm: (count: number) => (count === 1 ? "Bannir 1 membre" : `Bannir ${count} membres`),
  massRemoved: (count: number) => (count === 1 ? "1 membre retiré." : `${count} membres retirés.`),
  massBanned: (count: number) => (count === 1 ? "1 membre banni." : `${count} membres bannis.`),
  massSkippedLine: (total: number, details: string) =>
    `${total} ${total === 1 ? "ignoré" : "ignorés"}. ${details}`,
  massSkipReasons: {
    notAllowed: "Non autorisé",
    privileged: "Administrateurs et modérateurs",
    notMember: "Ne sont plus membres",
    alreadyBanned: "Déjà bannis",
  },
  raidLabel: "Bannir les arrivées récentes",
  raidHint: "Bannis toutes les personnes arrivées pendant cette durée. Utile en cas de raid.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Dernières ${minutes} minutes` : minutes === 60 ? "Dernière heure" : `Dernières ${minutes / 60} heures`,
  raidAction: "Bannir…",
  raidNone: "Personne n'est arrivé pendant cette durée.",
  raidBanTitle: (count: number) =>
    `Bannir ${count} ${count === 1 ? "personne arrivée" : "personnes arrivées"} récemment ?`,
  lockdownLabel: "Verrouillage",
  lockdownHint: "Tant qu'il est actif, toute nouvelle arrivée est refusée.",
  joinRateLabel: "Limite d'arrivées",
  joinRateHint: "Les arrivées au-delà de la limite attendent une approbation.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Désactivée" : `${joins} arrivées`),
  joinRateWindowLabel: "Période de la limite",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 heure" : minutes === 1 ? "1 minute" : `${minutes} minutes`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Admin",
  memberRolesLabel: (name: string) => `Rôles de ${name}`,
  moreRoles: (names: string) => `Autres rôles : ${names}`,
  memberMenuLabel: "Actions sur le membre",
  memberRolesMenu: "Rôles",
  memberRoleFailed: (roleName: string) => `Impossible de modifier ${roleName}`,
  manageRoles: "Gérer les rôles",
  manageRolesLabel: (name: string) => `Gérer les rôles de ${name}`,
  memberRolesEmpty: "Aucun rôle pour l'instant. Crées-en un dans les réglages du Space.",
  roleAssignTitle: (name: string, role: string) => `Donner ${role} à ${name} ?`,
  roleAssignDetail: (role: string) => `Cette personne obtient toutes les permissions de ${role}.`,
  roleAssignConfirm: "Donner le rôle",
  roleRemoveTitle: (name: string, role: string) => `Retirer ${role} à ${name} ?`,
  roleRemoveDetail: (role: string) => `Cette personne perd toutes les permissions de ${role}.`,
  roleRemoveConfirm: "Retirer le rôle",
  roleNotGrantableHint: "Il contient une permission que tu ne possèdes pas.",
  roleUpdating: "Enregistrement…",
  makeAdmin: "Nommer Admin",
  makeAdminTitle: (name: string) => `Nommer ${name} Admin ?`,
  makeAdminDetail:
    "Les admins ont toutes les permissions. Toi seul peux les retirer.",
  removeAdmin: "Retirer Admin",
  removeAdminTitle: (name: string) => `Retirer le statut d'Admin à ${name} ?`,
  removeAdminDetail:
    "Cette personne ne garde que les permissions de ses rôles et des valeurs par défaut de ce Space.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  // A member's person actions, for every reader.
  memberMessage: "Message",
  memberAddFriend: "Ajouter comme ami",
  memberAddFriendSending: "Envoi de la demande…",
  memberBlock: "Bloquer…",
  memberUnblock: "Débloquer…",
  memberRemoveFriend: "Retirer l'ami…",
  // Ownership offer (ADR 0063): the owner offers the Space to another member; nothing moves until they accept.
  offerOwnership: "Proposer la propriété",
  offerOwnershipEllipsis: "Proposer la propriété…",
  offerOwnershipTitle: (space: string, name: string) => `Proposer ${space} à ${name} ?`,
  offerOwnershipDetail: (_name: string) =>
    `Cette personne peut accepter et devenir propriétaire. D'ici là, tu restes propriétaire ; si elle accepte, tu perds tes droits de propriétaire et elle peut retirer ton statut d'Admin.`,
  offerInviteWarning:
    "Les liens et codes d'invitation que tu as créés cessent de fonctionner après son acceptation, sauf si tu gardes la permission d'inviter.",
  offerContinue: "Continuer",
  offerConfirmTitle: (space: string) => `Proposer la propriété de ${space} ?`,
  offerConfirmDetail: (name: string) => `Rien ne change tant que ${name} n'a pas accepté.`,
  // The words before and after the quoted name the owner types (the Space's, else the heir's).
  offerTypeBefore: (_kind: "space" | "owner") => "Tape",
  offerTypeAfter: (kind: "space" | "owner") =>
    kind === "space" ? "pour le proposer." : "pour le lui proposer.",
  offerDone: (name: string, space: string) => `${space} a été proposé à ${name}.`,
  offerRejected: "Seul le propriétaire peut proposer ce Space, et seulement à un autre membre.",
  memberNoLongerMember: (name: string) => `${name} n'est plus membre de ce Space.`,
  offerSelf: "Tu ne peux pas te proposer ce Space.",
  offerStale: "La propriété de ce Space a changé entre-temps.",
  offeredToWaiting: (name: string) => `Proposé à ${name} : en attente de son acceptation`,
  offerWithdraw: "Retirer",
  offerWithdrawn: "Proposition de propriété retirée.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner} t'a proposé la propriété de ${space}`,
  ownershipAccept: "Accepter la propriété",
  ownershipAcceptTitle: (space: string) => `Accepter la propriété de ${space} ?`,
  ownershipAcceptDetail:
    "La propriété change de mains maintenant. Tu ne pourras pas la rendre de toi-même.",
  ownershipAccepted: (space: string) => `Tu possèdes maintenant ${space}.`,
  ownershipDecline: "Refuser",
  ownershipDeclined: "Proposition de propriété refusée.",
  rolesLoading: "Chargement des rôles…",
  rolesEmpty: "Aucun rôle pour l'instant.",
  createRole: "Créer un rôle",
  createRoleTitle: "Créer un rôle",
  editRoleLabel: (name: string) => `Modifier ${name}`,
  editRoleTitle: (name: string) => `Modifier ${name}`,
  deleteRole: "Supprimer",
  deleteRoleLabel: (name: string) => `Supprimer ${name}`,
  deleteRoleTitle: (name: string) => `Supprimer le rôle ${name} ?`,
  deleteRoleDetail: "Toutes les personnes qui le possèdent en perdent les permissions. C'est irréversible.",
  roleNameLabel: "Nom du rôle",
  roleNameRequired: "Saisis un nom de rôle.",
  roleNameInvalid: "Utilise un nom plus court sans caractères spéciaux.",
  roleMemberCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} membre` : `${count} membres`;
  },
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "Aucune permission";
    const named = labels.join(", ");
    return more > 0 ? `${named} +${more} de plus` : named;
  },
  permissionNotHeldHint: "Tu ne possèdes pas cette permission, tu ne peux donc pas l'accorder.",
  roleAllPermissions: "Toutes les permissions",
  roleAllPermissionsDetail: "Sélectionne toutes les permissions. Seul le propriétaire du Space peut nommer des admins.",
  roleMaskRestrictedTitle: "Impossible d'enregistrer le rôle",
  roleMaskRestricted: "Pour enregistrer, retire les permissions sélectionnées que tu ne possèdes pas, ou demande à quelqu'un qui les possède.",
  roleAllPermissionsNotHeld: "Tu as besoin de toutes les permissions pour utiliser ce raccourci.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "Général";
      case "voice":
        return "Vocal";
      case "moderation":
        return "Modération";
      case "management":
        return "Gestion";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Ajouter des réactions";
      case "attach_files":
        return "Joindre des fichiers";
      case "view_channel":
        return "Voir les salons";
      case "send_message":
        return "Envoyer des messages";
      case "join_voice":
        return "Rejoindre le vocal";
      case "speak":
        return "Parler";
      case "stream":
        return "Diffuser";
      case "use_soundboard":
        return "Utiliser la table de sons";
      case "delete_others_messages":
        return "Supprimer les messages des autres";
      case "kick":
        return "Retirer des membres";
      case "ban":
        return "Bannir des membres";
      case "unban":
        return "Débannir des membres";
      case "invite":
        return "Inviter des personnes";
      case "install_app":
        return "Installer des applis";
      case "manage_channels":
        return "Gérer les salons";
      case "manage_expressions":
        return "Gérer les expressions";
      case "manage_roles":
        return "Gérer les rôles";
      case "manage_sounds":
        return "Gérer les sons";
      case "manage_space":
        return "Gérer le Space";
      case "mirror_space":
        return "Faire miroir de ce Space";
      case "edit_info":
        return "Modifier les infos du Space";
      case "moderate_members":
        return "Exclure temporairement des membres";
      case "moderate_messages":
        return "Modérer les messages";
      case "pin_messages":
        return "Épingler des messages";
      case "create_threads":
        return "Créer des fils";
      case "send_in_threads":
        return "Écrire dans les fils";
      case "manage_threads":
        return "Gérer les fils";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Salon privé",
  channelGranteesLegend: "Qui peut lire et écrire",
  granteeEveryone: "Tout le monde",
  granteeDeletedRole: "Rôle supprimé",
  granteeYou: (name: string) => `${name} (toi)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Lire et écrire" : "Lecture seule",
  readOnlyChannelNote: "Tu peux lire ce salon mais pas y publier.",
  channelSettings: "Réglages du salon",
  channelSettingsTitle: (channelName: string) => `Réglages de #${channelName}`,
  channelAccessHeading: "Accès",
  channelAccessLoading: "Chargement de l'accès…",
  channelAccessPrivateNote:
    "Privé : seules ces personnes, le propriétaire et les admins peuvent le lire.",
  channelAccessOpenNote: "Tous les membres peuvent lire ce salon.",
  revokeAccess: "Retirer",
  revokeAccessLabel: (name: string) => `Retirer l'accès de ${name}`,
  revokeAccessTitle: (name: string) => `Retirer l'accès de ${name} ?`,
  revokeAccessDetail:
    "Cette personne perd l'accès, sauf si un rôle ou le statut d'Admin le lui permet encore.",
  addAccessHeading: "Ajouter un accès",
  addAccessGranteeLabel: "Membre ou rôle",
  addAccessGranteePlaceholder: "Choisir qui…",
  addAccessGranteeRequired: "Choisis un membre ou un rôle.",
  addAccessModeLabel: "Permission",
  addAccess: "Ajouter",
  addAccessNoneLeft: "Toutes les personnes qui pourraient être ajoutées ont déjà accès.",
  addAccessRule: "Ajouter une règle",
  editAccessLabel: (name: string) => `Modifier l'accès de ${name}`,
  editAccessTitle: (name: string) => `Accès de ${name}`,
  saveAccess: "Enregistrer",
  editAccessNeedsAnotherGrant: "Garde une autre règle d'accès pour toi avant de modifier celle-ci.",
  addAccessHistoryLabel: "Peut voir les messages antérieurs",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "Permissions",
  channelPermissionsLoading: "Chargement des permissions…",
  channelPermissionsEmpty: "Aucune règle. Les membres utilisent les permissions du Space ici.",
  addPermissionRuleHeading: "Ajouter une règle de permission",
  permissionRuleTargetLabel: "Rôle ou tout le monde",
  permissionRuleTargetRequired: "Choisis un rôle ou tout le monde.",
  editPermissionRuleLabel: (name: string) => `Modifier les permissions de ${name}`,
  editPermissionRuleTitle: (name: string) => `Permissions de ${name}`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Par défaut";
      case "allow":
        return "Autoriser";
      case "deny":
        return "Refuser";
    }
  },
  permissionRuleAllowed: (labels: string) => `Autorisé : ${labels}`,
  permissionRuleDenied: (labels: string) => `Refusé : ${labels}`,
  removePermissionRule: "Retirer",
  removePermissionRuleLabel: (name: string) => `Retirer la règle de ${name}`,
  removePermissionRuleTitle: (name: string) => `Retirer la règle de ${name} ?`,
  removePermissionRuleDetail: "Les permissions de ce salon reviennent à ce que le Space accorde.",
  removeCategoryPermissionRuleDetail: "Les permissions de cette catégorie reviennent à ce que le Space accorde.",
  categoryPermissionsTitle: (name: string) => `Permissions de ${name}`,
  categoryPermissionsEmpty: "Aucune règle. Les salons synchronisés avec cette catégorie utilisent les permissions du Space.",
  // A channel's standing against its category's permissions (synced or its own).
  syncWithCategory: "Synchroniser avec la catégorie",
  syncWithCategoryTitle: (channel: string, category: string) => `Synchroniser #${channel} avec ${category} ?`,
  syncWithCategoryDetail: "Les règles de permission propres au salon sont remplacées par celles de la catégorie.",
  syncWithCategoryConfirm: "Synchroniser",
  syncedWithCategoryToast: "Synchronisé avec la catégorie",
  permissionsSyncedWith: (category: string) => `Synchronisé avec ${category}`,
  permissionsFollowTip: "Un salon ne suit une catégorie qu'une fois que tu l'as appliquée. Le déplacer ne change rien.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `Suit ${name} (supprimée)` : `Suit ${name}`),
  keepOwn: "Garder les siennes",
  keepOwnTitle: (channel: string) => `Garder les permissions de #${channel} comme propres au salon ?`,
  keepOwnDetail: "Rien ne change pour les membres maintenant. Les changements futurs de la catégorie ne l'atteindront plus.",
  keptOwnToast: "Les permissions sont désormais propres au salon",
  moveSyncTitle: (category: string) => `Appliquer les réglages de ${category} ?`,
  moveSyncDetail: "Déplacer un salon ne change jamais qui peut faire quoi. Applique les réglages de la catégorie, ou garde les permissions du salon telles quelles.",
  moveKeepPermissions: "Garder les permissions",
  permissionsOwn: "Permissions propres",
  attachFilesNotAllowed: "Tu ne peux pas joindre de fichiers dans ce salon.",

  copyLink: "Copier le lien",
  copied: "Copié",
  copyFailed: "Impossible de copier dans le presse-papiers.",

  joinWithLink: "Rejoindre avec un code ou un lien",
  joinWithLinkTitle: "Rejoindre un Space",
  joinPreviewInviteOnly: "Ce Space nécessite une invitation personnelle.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Chargement du Space…",
    failed: "Impossible de charger l'aperçu. Tu peux quand même rejoindre.",
    previewsOff: "Les aperçus de liens sont désactivés dans les Réglages, donc les détails du Space ne sont pas chargés. Tu peux quand même rejoindre.",
    privateMode: "Le mode privé est activé, donc aucun aperçu n'est chargé. Tu peux quand même rejoindre.",
    stillJoin: "Tu peux quand même rejoindre.",
    retry: "Réessayer",
  },
  spaceFull: "Ce Space est plein",
  joinLinkRequired: "Saisis un code d'invitation ou colle un lien.",
  joinDisplayNameLabel: "Nom pour le propriétaire",
  joinDisplayNameHint: "Affiché uniquement si l'adhésion nécessite l'approbation du propriétaire.",
  joinNoteLabel: "Note pour le propriétaire",
  joinNoteTooLong: "Cette note est trop longue.",
  joinHistoryLabel: "Historique",
  joinHistoryLast7Days: "7 jours",
  joinHistoryLast30Days: "30 jours",
  joinHistoryLast90Days: "90 jours",
  joinHistoryAll: "Tout",
  join: "Rejoindre",
  joining: "Adhésion…",
  close: "Fermer",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Réglages du Space",
  mirrorOnDevice: "Miroir sur cet appareil",
  mirrorBadge: "Miroir",
  mirrorBadgeHelp: "Garde l'historique et les fichiers de ce Space disponibles.",
  mirrorIndicator: "Cet appareil garde ce Space disponible pour les autres",
  mirrorEnable: "Activer le miroir",
  mirrorHelp: "Garde l'historique et les fichiers de ce Space ici pour les membres. Yappers doit rester ouvert.",
  mirrorNotSaved: "Le réglage du miroir n'a pas été enregistré. Réessaie.",
  grantBotMirror: "Autoriser ce bot à répliquer le Space",
  mirrorRole: "Répliquer le Space",
  mirrorSpacePermissionDescription: "Peut garder une copie complète de ce Space et la partager avec les membres.",
  mirrorNotPermitted: "Ton rôle ne permet pas de faire miroir de ce Space.",
  mirrorRevoked: "Le miroir s'est arrêté : ton rôle ne le permet plus.",
  mirrorLimit: "Limite de stockage",
  mirrorLimitUnlimited: "Illimitée",
  mirrorLimitCustom: "Personnalisée",
  mirrorLimitCustomLabel: "Limite personnalisée",
  mirrorLimitCustomRange: "Au moins 1 Go",
  mirrorUsage: (held: string, limit: string): string => `Sur cet appareil : ${held} sur ${limit}`,
  mirrorUsageUnlimited: (held: string): string => `${held} sur cet appareil (illimité)`,
  mirrorAtLimit: "Limite du miroir atteinte : aucun nouveau fichier n'est gardé pour ce Space.",
  mirrorOffTitle: "Désactiver le miroir ?",
  mirrorOffHelp: "Cet appareil cesse de garder et de partager l'historique et les fichiers de ce Space.",
  mirrorTurnOff: "Désactiver le miroir",
  mirrorFreeKept: (size: string): string => `Supprimer aussi les données gardées pour ce Space (${size})`,
  mirrorFreed: (size: string): string => `Les données gardées pour ce Space ont été supprimées (${size}).`,
  mirrorPausedDiskFull: "Miroir en pause : ce disque est presque plein.",
  wakerOnDevice: "Réveiller les membres endormis",
  wakerHelp: "Envoie un réveil sans contenu via la boîte aux lettres de chaque membre endormi pendant que cet appareil est ouvert.",
  wakerNotSaved: "L'interrupteur de réveil n'a pas été enregistré. Réessaie.",
  wakerNotPermitted: "Ton rôle ne permet pas de réveiller les membres de ce Space.",
  keysNeedUpdate: "Les clés ne sont pas renouvelées ici après les retraits tant que tu n'as pas mis Yappers à jour. Mets-le à jour ou demande au propriétaire de les renouveler.",
  settingsPanelTitle: "Réglages du Space",
  joinPolicyHeading: "Qui peut rejoindre",
  joinPolicyLoading: "Chargement de la politique d'adhésion…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Sur invitation";
      case "approval":
        return "Lien, puis approbation";
      case "open":
        return "Toute personne avec un lien";
    }
  },
  joinLinkCreate: "Créer un lien d'adhésion",
  joinSettingsOpen: "Paramètres d'adhésion",
  joinLinkCreating: "Création du lien d'adhésion…",
  joinLinkUnavailable: "Autorise les liens dans la politique avant d'en créer un.",
  // Join links as records (6e E1): their own expiry, use limit and approval.
  joinLinkExpiryLabel: "Expire après",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    if (lifetimeMs === null) return "Jamais";
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) {
      const minutes = Math.round(hours * 60);
      const plural = new Intl.PluralRules("fr-FR").select(minutes);
      return plural === "one" ? `${minutes} minute` : `${minutes} minutes`;
    }
    if (hours < 24) {
      const plural = new Intl.PluralRules("fr-FR").select(hours);
      return plural === "one" ? `${hours} heure` : `${hours} heures`;
    }
    return hours === 24 ? "1 jour" : `${hours / 24} jours`;
  },
  joinLinkUsesLabel: "Utilisations max.",
  joinLinkUses: (uses: number | null): string => {
    if (uses === null) return "Sans limite";
    const plural = new Intl.PluralRules("fr-FR").select(uses);
    return plural === "one" ? `${uses} utilisation` : `${uses} utilisations`;
  },
  joinLinkApprovalLabel: "Approuver chaque adhésion",
  joinLinksHeading: "Liens actifs",
  joinLinksLoading: "Chargement des liens…",
  joinLinkUsed: (uses: number, maxUses: number | null): string => {
    if (maxUses === null) {
      const plural = new Intl.PluralRules("fr-FR").select(uses);
      return plural === "one" ? "Utilisé 1 fois" : `Utilisé ${uses} fois`;
    }
    const plural = new Intl.PluralRules("fr-FR").select(maxUses);
    return `${uses} sur ${maxUses} ${plural === "one" ? "utilisation" : "utilisations"}`;
  },
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "Sans expiration";
    const plural = new Intl.PluralRules("fr-FR");
    switch (remaining.unit) {
      case "expired":
        return "Expiré";
      case "minutes":
        return plural.select(remaining.count) === "one"
          ? `${remaining.count} min restante`
          : `${remaining.count} min restantes`;
      case "hours":
        return plural.select(remaining.count) === "one"
          ? `${remaining.count} h restante`
          : `${remaining.count} h restantes`;
      case "days":
        return plural.select(remaining.count) === "one"
          ? `${remaining.count} jour restant`
          : `${remaining.count} jours restants`;
    }
  },
  joinLinkStopped: "Ne fonctionne plus",
  joinLinkNeedsApproval: "Approbation",
  joinLinkOtherDevice: "Créé sur un autre appareil",
  joinLinkCopyLabel: (index: number): string => `Copier le lien ${index}`,
  joinLinkRevoke: "Révoquer",
  joinLinkRevokeLabel: (index: number): string => `Révoquer le lien ${index}`,
  joinLinkRevokeTitle: "Révoquer ce lien ?",
  joinLinkRevokeDetail: "Plus personne ne pourra rejoindre avec.",
  joinLinkRevokeConfirm: "Révoquer le lien",
  joinSurge: (joins: number, until: string): string => {
    const plural = new Intl.PluralRules("fr-FR").select(joins);
    const joinsText = plural === "one" ? `${joins} adhésion` : `${joins} adhésions`;
    return `Raid possible : ${joinsText} dans la dernière heure. Les adhésions par lien nécessitent une approbation jusqu'à ${until}.`;
  },

  // New member history policy (S35d, owner decision 55).
  historyPolicyHeading: "Historique des messages",
  historyPolicyLoading: "Chargement du réglage d'historique…",
  historyPolicyLabel: "Montrer l'historique aux nouveaux membres",
  historyPolicyHint: "Désactivé : les nouveaux membres ne voient que les messages envoyés après leur arrivée.",

  joinRequestsLoading: "Chargement des demandes…",
  joinRequestsErrorTitle: "Demandes indisponibles",
  joinRequestsEmpty: "Aucune demande en attente.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    const base = plural === "one"
      ? "1 demande a été refusée parce que la liste était pleine."
      : `${count} demandes ont été refusées parce que la liste était pleine.`;
    return when === null ? base : `${base} Dernière en date : ${when}.`;
  },
  joinRequestUnnamed: "Quelqu'un",
  approveRequest: "Approuver",
  denyRequest: "Refuser",
  // #35: the requests this device sent, in the Spaces list; #36: the requests an approver sees.
  pendingJoinsTitle: "Demandes envoyées",
  pendingJoinWaiting: "En attente d'approbation",
  pendingJoinWaitingForMember: "En attente d'un membre",
  pendingJoinDeclined: "Demande refusée",
  pendingJoinHoverWaiting: "En attente que quelqu'un te laisse entrer",
  pendingJoinHoverWaitingForMember: "En attente qu'un membre se connecte pour te laisser entrer",
  pendingJoinHoverDeclined: "Ta demande a été refusée",
  pendingJoinUnnamed: "Un Space",
  pendingJoinCancel: "Annuler la demande",
  pendingJoinDismiss: "Ignorer",
  pendingJoinCancelTitle: (name: string) => `Annuler ta demande pour rejoindre ${name} ?`,
  pendingJoinCancelDescription: "Tu peux refaire une demande avec le même code ou lien.",
  joinRequestSent: "Demande envoyée",
  joinRequestSentDetail: "Le Space apparaît dans ta liste en attendant l'approbation.",
  joinQueued: "Adhésion en file",
  joinQueuedDetail: "La demande sera renvoyée quand un membre sera en ligne.",
  joinDeclined: (name: string) => `${name} a refusé ta demande`,
  openSpace: "Ouvrir",
  joinRequestsReview: "Examiner",
  joinRequestsTitle: "Demandes d'adhésion",
  joinRequestsCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} demande d'adhésion` : `${count} demandes d'adhésion`;
  },
  approveAllRequests: (count: number) => `Tout approuver (${count})`,
  approveAllTitle: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? "Approuver 1 demande ?" : `Approuver ${count} demandes ?`;
  },
  approveAllDescription: "Chaque personne rejoint le Space maintenant.",
  // #52: the person-or-role picker.
  searchPersonOrRolePlaceholder: "Rechercher des personnes ou des rôles",
  searchPersonPlaceholder: "Rechercher des personnes",
  searchPersonHint: "Tape un nom pour trouver des personnes.",
  searchingMembers: "Recherche…",
  searchMembersFailed: "Impossible de charger les résultats. Réessaie.",
  searchNoMatch: "Aucun résultat.",
  searchShowMore: "Afficher plus",
  removeGrantee: (name: string) => `Retirer ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `Icône de ${name}`,
  setAvatar: "Définir l'icône",
  changeAvatar: "Changer d'icône",
  removeAvatar: "Retirer l'icône",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Gérer les catégories",
  manageCategoriesTitle: "Gérer les catégories",
  newCategoryNameLabel: "Nom de la nouvelle catégorie",
  categoryNameRequired: "Saisis un nom de catégorie.",
  createCategory: "Créer une catégorie",
  categoriesEmpty: "Aucune catégorie pour l'instant.",
  categoryChannelCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} salon` : `${count} salons`;
  },
  archiveCategory: "Archiver",
  moveChannelUp: "Déplacer le salon vers le haut",
  moveChannelDown: "Déplacer le salon vers le bas",
  moveChannelToCategory: "Déplacer dans une catégorie",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Type de salon",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Les Spaces que tu crées ou rejoins apparaissent dans le sélecteur.",
  pickChannelTitle: "Choisir un salon",
  noChannelsTitle: "Aucun salon pour l'instant",
  channelMissingTitle: "Ce salon n'est pas ici",
  channelMissingDescription: "Il a été supprimé, ou tu n'y as plus accès.",
  spaceDepartedTitle: "Tu n'es plus membre",
  invitePeople: "Inviter des personnes",
  markAllRead: "Tout marquer comme lu",
  markAllReadFailed: "Impossible de marquer le Space comme lu.",
  spaceMenu: (name: string) => `Menu de ${name}`,
  changeBackdrop: "Changer le fond…",
  backdropTitle: (name: string) => `Fond de ${name}`,
  backdropDescription: "Uniquement sur cet appareil.",
  backdropLegend: "Fond",
  backdropSave: "Enregistrer le fond",
  optional: "Facultatif",
  channelActions: (channelName: string) => `Actions pour #${channelName}`,
  moveFailed: (channelName: string) => `Impossible de déplacer #${channelName}`,
  privateLabel: "Privé",
  readOnlyLabel: "Lecture seule",
  timelineDegradedTitle: "Impossible d'actualiser le salon",
  removedMemberMayRead: "Un membre retiré peut encore lire les nouveaux messages ici jusqu'à ce qu'un admin soit en ligne.",
  channelStartLine: "C'est le début du salon.",
  channelStartDivider: (channelName: string) => `Début de #${channelName}`,
  groupStartDivider: (groupName: string) => `Début de ${groupName}`,
  groupStartWelcome: (groupName: string) => `Bienvenue dans ${groupName}`,
  groupStartLine: "C'est le début du groupe.",
  authorYou: "Toi",
  today: "Aujourd'hui",
  yesterday: "Hier",
  jumpToNewest: (count: number) => {
    if (count === 0) return "Aller au plus récent";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} nouveau message` : `${count} nouveaux messages`;
  },
  newMessagesDivider: "Nouveaux messages",
  newMessageAnnouncement: (name: string, text: string) => `${name} : ${text}`,
  olderFailed: "Impossible de charger les messages plus anciens.",
  newerFailed: "Impossible de charger les messages plus récents.",
  messageActions: "Actions du message",
  copyText: "Copier le texte",
  deleteMessageTitle: "Supprimer ce message ?",
  deleteMessageDetail: (channelName: string) =>
    `Il est retiré pour tout le monde dans #${channelName}.`,
  deleteFailed: "Impossible de supprimer le message",

  // Polls.
  pollCreate: "Créer un sondage",
  pollQuestion: "Question",
  pollOption: "Option",
  pollAddOption: "Ajouter une option",
  pollRemoveOption: "Retirer l'option",
  pollSingleChoice: "Choix unique",
  pollMultipleChoice: "Choix multiple",
  pollShowVoters: "Afficher qui a voté",
  pollShowVotersNote: "Désactivé, seuls les compteurs s'affichent. Les votes restent signés, donc les membres qui inspectent peuvent voir qui a voté.",
  pollCountsOnly: "Compteurs seulement",
  pollNoEnd: "Sans fin",
  pollOneHour: "1 heure",
  pollOneDay: "1 jour",
  pollThreeDays: "3 jours",
  pollOneWeek: "1 semaine",
  pollVotes: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} vote` : `${count} votes`;
  },
  pollVoters: "Votants",
  pollEnded: "Terminé",
  pollEnd: "Terminer le sondage",
  pollEndTitle: "Terminer ce sondage ?",
  pollEndDetail: "Plus personne ne pourra voter après. Les résultats restent visibles.",
  pollFailed: "Impossible de mettre à jour le sondage",
  pollCreateFailed: "Impossible de créer le sondage",
  pollVotersLoading: "Chargement des votants…",
  pollVotersEmpty: "Personne n'a encore choisi cette option.",
  pollLoadMore: "Charger plus",
  pollVotersFailed: "Impossible de charger les votants.",
  pollOptionAria: (option: string, count: number, percent: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    const votes = plural === "one" ? `${count} vote` : `${count} votes`;
    return `${option}, ${votes}, ${percent} pour cent`;
  },
  pollEndsIn: (label: string) => `Se termine dans ${label}`,
  pollCreateAction: "Créer",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Réactions",
  addReaction: "Ajouter une réaction",
  reactionPickerLabel: "Choisir une réaction",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    const reactions = plural === "one" ? `${count} réaction` : `${count} réactions`;
    return `${emoji} ${reactions}${mine ? ", dont la tienne" : ""}`;
  },
  reactorsLoading: "Chargement des personnes qui ont réagi…",
  reactorsFailed: "Impossible de charger qui a réagi.",
  reactors: (names: readonly string[], more: number, emoji: string) => {
    const others = more > 0
      ? ` et ${more} ${new Intl.PluralRules("fr-FR").select(more) === "one" ? "autre" : "autres"}`
      : "";
    return `${names.join(", ")}${others} ont réagi avec ${emoji}`;
  },
  reactionFailed: "Impossible de mettre à jour ta réaction",
  pinMessage: "Épingler le message",
  unpinMessage: "Désépingler le message",
  pinnedMarker: "Épinglé",
  pinFailed: "Impossible d'épingler le message",
  unpinFailed: "Impossible de désépingler le message",
  pinnedMessages: "Messages épinglés",
  pinnedPanelTitle: (channelName: string) => `Épinglés dans #${channelName}`,
  pinnedListLabel: (channelName: string) => `Messages épinglés dans #${channelName}`,
  pinnedClose: "Fermer les messages épinglés",
  pinnedLoading: "Chargement des messages épinglés…",
  pinnedErrorTitle: "Impossible de charger les épingles",
  pinnedEmpty: "Aucun message épinglé dans ce salon pour l'instant.",
  pinnedMore: "Afficher plus",
  pinnedLoadingMore: "Chargement de plus d'épingles…",
  pinnedMoreFailed: "Impossible de charger plus d'épingles.",
  messageSentDescription: "Sur cet appareil ; pas encore livré à qui que ce soit",
  messageDeliveredDescription: "Livré à un appareil d'une autre personne",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Impossible d'envoyer. ${reason}`,
  sent: "Envoyé",
  // A message the send queue still holds (MC3 finding F2).
  messageQueued: "En attente d'envoi",
  messageSending: "Envoi",
  messageNotSent: "Non envoyé",
  discardMessage: "Abandonner",
  editingMessage: "Modification du message",
  keyEscape: "Échap",
  keyEnter: "Entrée",
  editHintCancel: "pour annuler,",
  editHintSave: "pour enregistrer",
  editedMessageDeleted: "Ce message a été supprimé",
  composerLabel: (channelName: string) => `Message pour #${channelName}`,
  searchClear: "Effacer la recherche",
  searchResultsTitle: (channelName: string) => `Résultats dans #${channelName}`,
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} résultat` : `${count} résultats`;
  },
  searchNoneYet: "Aucun résultat pour l'instant. Les messages plus anciens restent à chercher.",
  searchNoMore: "Plus de résultats",
  searchMoreFailed: "Impossible de charger plus de résultats.",
  searchJumpFurther: "Ce message est plus ancien que l'historique chargé.",
  searchKeepLoading: "Continuer le chargement",
  searchJumpMissing: "Ce message n'est plus dans l'historique du salon.",
  searchJumpFailed: "Impossible de charger les messages plus anciens. Réessaie.",
  // Messages from someone the reader blocked (plan slice S40): collapsed until shown.
  blockedMessages: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one"
      ? `${count} message d'une personne que tu as bloquée`
      : `${count} messages d'une personne que tu as bloquée`;
  },
  blockedShow: "Afficher",
  blockedHide: "Masquer",
  spaceMenuUnnamed: "Menu du Space",
  channelMoved: (channelName: string) => `#${channelName} déplacé`,
  emptyChannelWelcome: (channelName: string) => `Bienvenue dans #${channelName}`,
  emptyChannelText: "C'est le début du salon.",
  emptyChannelCaption: "Aucun message pour l'instant. Dis bonjour.",
  attachmentSavedOffline: "Sur l'appareil",

  errorMessage: (code: string | null): string => commandErrorMessage("fr", code, "scopedSpaces.errorMessage"),
} as const;
