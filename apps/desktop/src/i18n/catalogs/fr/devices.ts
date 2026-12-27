import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Appareil révoqué",
  thisDeviceRevoked: "Cet appareil a été révoqué",
  thisDeviceRevokedDetail: "Cet appareil ne peut plus se connecter. Utilise tes mots de récupération ou un autre appareil pour revenir.",
  setUpAgain: "Reconfigurer cet appareil",
  setUpAgainTitle: "Reconfigurer cet appareil ?",
  setUpAgainDetail:
    "Cet appareil repart de l'association ou de la restauration avec tes mots. Les anciennes données sont conservées à part sur cet ordinateur, pas supprimées.",
  setUpAgainConfirm: "Reconfigurer",
  title: "Appareils",
  backToSettings: "Retour aux réglages",
  fieldTitle: "Carte des appareils",
  archiveTitle: "Appareils retirés",
  connectedTitle: "Connexions",

  connectedRefresh: "Actualiser",
  connectedLoading: "Chargement des connexions…",
  connectedUpdating: "Mise à jour des connexions…",
  connectedUnavailable: "Les détails des connexions en direct ne sont pas encore disponibles.",
  connectedUnavailableHint: "Réessaie quand le réseau est prêt.",
  orbitFailed: "Impossible d’afficher la carte des appareils.",
  connectedReadFailed: "Échec de l'actualisation des connexions",
  connectedRetryHint: "Réessaie pour lire les connexions actuelles.",
  connectedEmpty: "Connecté à personne pour l'instant.",
  connectedPartial: "Certaines connexions peuvent manquer dans cette lecture.",
  connectedCaptured: "Dernière lecture",
  connectedCount: (count: number, partial: boolean) => {
    const prefix = partial ? "Au moins " : "";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${prefix}${count} connecté` : `${prefix}${count} connectés`;
  },
  connectedServersTitle: "Serveurs",
  connectedOtherTitle: "Autres connexions",
  connectedServerMailbox: "Boîte aux lettres",
  connectedServerPush: "Serveur de notifications",
  connectedServerMirror: (space: string) => `Miroir du Space : ${space}`,
  connectedServerMirrorGeneric: "Miroir du Space",
  connectedFriend: "Ami",
  connectedMember: "Membre du Space",
  connectedBot: "Bot",
  connectedPairing: "Appairage",
  connectedFriendRequest: "Demande d’ami",
  connectedJoinRequest: "Demande d’adhésion",
  connectedUnknown: "Connexion inconnue",
  connectedDirectLan: "Direct · même réseau",
  connectedDirectInternet: "Direct · internet",
  connectedRelayHost: (host: string) => `Relais · ${host}`,
  connectedSince: "Connecté depuis",
  logDmReceived: "DM reçu",
  logDmSent: "DM envoyé",
  logReadReceipt: "Accusé de lecture",
  logSpaceMessage: (space: string | null) => space === null ? "Message du Space" : `Message du Space · ${space}`,
  logMailboxFetch: "Boîte aux lettres consultée",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Direct" : path === "relayed" ? "Via relais" : "Chemin inconnu",
  ledgerTitle: "Tes appareils",
  ledgerDescription: "Cet appareil d'abord, puis tes autres appareils.",
  hideRemoved: "Masquer les appareils retirés",
  securityNotesTitle: "Notes de sécurité",
  rootSeedNote:
    "Tes mots de récupération contrôlent ton compte. Ils ne sont jamais envoyés à un appareil que tu associes.",
  pairingNote:
    "Ajoute un appareil à ton compte. Il peut lui falloir un instant pour rattraper.",
  revocationNote:
    "Révoquer déconnecte un appareil. Cela ne peut pas effacer ce qu'il a déjà.",
  emptyTitle: "Cet appareil n'est pas listé",
  emptyDescription:
    "Pas encore dans ta liste d'appareils. Réessaie dans un instant.",
  unavailableTitle: "Les appareils ne sont pas encore disponibles",
  unavailableDescription:
    "Ton compte n'a pas encore chargé sa liste d'appareils. Réessaie.",
  onlyThisDeviceTitle: "Juste cet appareil pour l'instant",
  onlyThisDeviceDescription:
    "Associe un autre appareil pour utiliser Yappers là-bas aussi.",
  activeCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} connecté` : `${count} connectés`;
  },
  pendingCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} non associé` : `${count} non associés`;
  },
  inactiveCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} inactif` : `${count} inactifs`;
  },
  conflictCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} nécessite ton attention` : `${count} nécessitent ton attention`;
  },
  revokedCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} retiré` : `${count} retirés`;
  },
  openDetails: (name: string) => `Ouvrir les détails de ${name}`,
  inspectorTitle: "Détails de l'appareil",
  closeDetails: "Fermer les détails de l'appareil",
  connectionOnline: "En ligne",
  connectionChecking: "Vérification de la connexion",
  connectionOffline: "Hors ligne",
  connectionUnknown: "Connexion inconnue",
  statusLabel: "État",
  nameLabel: "Nom",
  platformLabel: "Plateforme",
  addedLabel: "Ajouté",
  lastSeenLabel: "Dernière activité",
  rename: "Renommer",
  renameTitle: "Renommer cet appareil",
  renameDescription: "Le nom que vos autres appareils voient pour celui-ci.",
  renameLabel: "Nom de l'appareil",
  renameReset: "Utiliser le nom de l'ordinateur",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "ID de l'appareil",
  keyVersion: "Version de la clé",
  endpoint: "ID réseau",
  endpointNotProjected: "Non disponible",
  copyDeviceId: "Copier l'ID de l'appareil",
  copyEndpointId: "Copier l'ID réseau",
  copyManifestId: "Copier l'ID de la liste d'appareils",
  deviceIdCopied: "ID de l'appareil copié.",
  deviceIdCopyFailed: "Impossible de copier l'ID de l'appareil.",
  endpointIdCopied: "ID réseau copié.",
  endpointIdCopyFailed: "Impossible de copier l'ID réseau.",
  manifestCopied: "ID de la liste d'appareils copié.",
  manifestCopyFailed: "Impossible de copier l'ID de la liste d'appareils.",
  technicalDetails: "Détails techniques",
  manifestId: "ID de la liste d'appareils",
  revokeExplanation:
    "Déconnecte cet appareil. Il ne peut plus lire les nouveaux messages ni agir en ton nom.",
  revokeLocalNote:
    "Tu utilises cet appareil, il ne peut donc pas être révoqué depuis ici.",
  revokedNote: "Cet appareil a été déconnecté de ton compte.",
  revokeNeedsAdminNote:
    "Pour retirer des appareils, active l'administration sur cet appareil avec tes mots de récupération.",
  revokeUnavailableNote: "Cet appareil ne peut pas être révoqué pour l'instant.",
  removedTitle: "Appareil introuvable",
  removedDescription:
    "Cet appareil n'est plus dans la liste d'appareils de ton compte.",
  detailHelp:
    "Affiche l'un de tes appareils. Le révoquer le déconnecte de ton compte.",
  comparisonTitle: "Vérifie les mots",
  comparisonApproverStep: "Le nouvel appareil affiche quatre mots. Continue seulement s'ils sont identiques.",
  comparisonApproverAccount: "Ajout à",
  comparisonNoName: "Aucun nom",
  comparisonMatch: "Identiques",
  comparisonMismatch: "Différents",
  comparisonApproverConfirmed: "En attente du nouvel appareil…",
  comparisonWhy: "Pourquoi des mots ?",
  comparisonWhyBody:
    "Des mots identiques signifient que tes deux appareils se parlent entre eux, et non à quelqu'un qui a copié ton code. Pas de mots sur l'autre appareil ? Choisis « Ils ne correspondent pas ».",
  pairingAuthorityExplanation:
    "Le nouvel appareil obtient un accès complet à ton compte.",
  pairingEnterCode: "Saisir un code à la place",
  showCodeStep: "Sur ton nouvel appareil, choisis « Associer à un autre appareil ». Un téléphone scanne ce QR ; un ordinateur tape le code court.",
  shortCodeLabel: "Code court",
  longCodeToggle: "Afficher le code long",
  enterCodeInstead: "Saisir un code à la place",
  showCodeInstead: "Afficher un code à la place",
  codeExpired: "Ce code a expiré.",
  newCode: "Nouveau code",
  keepCodePrivateBody:
    "Ne le scanne qu'avec ton propre appareil. Ne le montre pas dans un partage d'écran ni sur une photo.",
  reachingNewDevice: "Connexion…",
  comparisonApproverStepReverse:
    "Touche les quatre mots affichés par ton nouvel appareil, puis choisis « Ils correspondent ».",
  comparisonWhyBodyReverse:
    "Pas de mots sur ton nouvel appareil ? Quelqu'un d'autre a utilisé ce code. Choisis « Ils ne correspondent pas ».",
  pairingApproved: "Appareil approuvé",
  pairingApprovedDetail: "L'appareil a été ajouté. Il peut lui falloir un instant pour rattraper.",
  adminSeedExplanation:
    "Permet à cet appareil de gérer tes appareils. Les mots sont effacés dès que tu valides.",
  revokeDevice: "Révoquer l'appareil",
  revokeConfirmTitle: (name: string) => `Révoquer ${name} ?`,
  revokeConfirmDescription:
    "Il ne pourra plus lire les nouveaux messages ni agir en ton nom. Il garde ce qu'il a.",
  cleanupLabel: "Supprimer aussi ses messages récents partout",
  cleanupOff: "Désactivé",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 heure" : windowMs === 86_400_000 ? "24 heures" : "7 jours",
  cleanupCounting: "Comptage…",
  cleanupCount: (count: number) => {
    if (count === 0) return "Rien ne sera supprimé";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one"
      ? "1 message sera supprimé"
      : `${count} messages seront supprimés`;
  },
  cleanupDone: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} message supprimé` : `${count} messages supprimés`;
  },
  revoked: "Appareil révoqué",
  neverConnectedNote: "Cet appareil n'a jamais terminé son association.",
  removeDevice: "Retirer",
  removeConfirmTitle: (name: string) => `Retirer ${name} ?`,
  removeConfirmDescription: "Il n'a jamais terminé son association. Il sera retiré de ton compte.",
  removeDone: "Appareil retiré",
  revokeCommittedDegraded:
    "L'appareil a été révoqué, mais certaines vues peuvent mettre un instant à se mettre à jour.",
  pairDevice: "Associer un appareil",
  localDevice: "Cet appareil",
  otherDevice: (index: number | null) =>
    index === null ? "Un autre appareil" : `Un autre appareil ${index}`,
  enableAdmin: "Activer l'admin",
  enableAdminSubtitle: "Saisis les mots de récupération de ton compte",
  seedWords: "Mots de récupération",
  seedWordN: (index: number) => `Mot de récupération ${index}`,
  showSeedWords: "Afficher les mots",
  pairNewDevice: "Associer un nouvel appareil",

  pairingCode: "Code d'association",
  pairingCodeHint: "Le code court du nouvel appareil (XXXXX-XXXXX) ou son code long.",
  pairingConnecting: "Connexion…",
  pairingCodeInvalid: "Ce n'est pas un code d'association. Copie le code entier depuis le nouvel appareil.",
  pair: "Associer",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Connecté";
      case "revoked":
        return "Retiré";
      case "conflict":
        return "Nécessite ton attention";
      case "pending":
        return "Non associé";
      case "inactive":
        return "Inactif";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Retrait…";
      case "publishing":
        return "Fin du retrait…";
      case "failed":
        return "Le retrait n'a pas abouti";
    }
  },
  retryRemoval: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? "Réessayer le retrait" : `Réessayer ${count} retraits`;
  },
  removalTitle: "Retraits d'appareils",
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    fetchUnlock: "Déverrouille ton compte pour demander une copie de ta sauvegarde.",
    unlockToFetch: "Déverrouiller et demander",
    askPending: "Ta demande précédente est encore en cours. Réessaie dans un instant.",
    title: "Restauration de ton compte",
    connectingDevice: (name: string) => `Connexion à ton appareil ${name}…`,
    searching: "Recherche de ta sauvegarde",
    searchingDetail:
      "Tes amis de confiance en gardent une copie chiffrée. Cela peut prendre quelques minutes.",
    found: "Sauvegarde trouvée. Restauration…",
    needsUnlock: "Ta sauvegarde a été trouvée. Déverrouille pour la restaurer.",
    restore: "Restaurer",
    installed: "Amis et Spaces restaurés",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) => {
      const plural = new Intl.PluralRules("fr-FR");
      const friends = plural.select(contacts) === "one"
        ? `${contacts} ami restauré` : `${contacts} amis restaurés`;
      const spacesText = plural.select(spaces) === "one"
        ? `${spaces} Space restauré` : `${spaces} Spaces restaurés`;
      return `${friends}, ${waiting} en attente d'amis, ${failed} non vérifiés ; ${spacesText}.`;
    },
    continueWithoutBackup: "Passer la sauvegarde",
    skipTitle: "Démarrer sans ta sauvegarde ?",
    skipDescription: "Tes amis gardent ton ancienne sauvegarde pour l'instant. Dès que tu sauvegardes à nouveau, elle remplace la leur.",
    continue: "Continuer",
    reviewTitle: "Retirer les appareils inutilisés",
    reviewLead: "Tant que tu ne les retires pas, ces appareils peuvent encore lire tes nouveaux messages.",
    lastSeen: (ago: string) => `Dernière activité : ${ago}`,
    notSeen: "Pas vu depuis la restauration",
    removeSelected: (count: number) => `Retirer la sélection (${count})`,
    keepAll: "Tout garder",
    reviewDone: "Terminé",
    removeTitle: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Retirer 1 appareil ?" : `Retirer ${count} appareils ?`;
    },
    removeDescription: "Ils cessent de recevoir tes messages. Un appareil que tu gardes peut être associé à nouveau.",
    removed: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} appareil retiré` : `${count} appareils retirés`;
    },
    removeIncomplete: "Certains appareils n'ont pas été retirés. Réessaie depuis Appareils.",
    removeSkipped: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? "1 appareil sélectionné n'a pas été retiré car il n'est plus éligible."
        : `${count} appareils sélectionnés n'ont pas été retirés car ils ne sont plus éligibles.`;
    },
    confirmTitle: "Ta sauvegarde a été trouvée",
    settingsOverwrite: "Terminer la restauration peut remplacer les réglages de cet appareil par ceux de la sauvegarde.",
    targetChanged: "Cette sauvegarde n’est plus disponible pour la restauration.",
    searchFailed: "La recherche de la sauvegarde n’a pas pu aboutir.",
    confirmBody: (holder: string | null) =>
      `${holder ?? "Un ami de confiance"} garde une copie de ta sauvegarde. La restaurer ?`,
    confirmMade: "Créée",
    confirmFound: "Trouvée",
    confirmHolds: "Contient",
    holds: (contacts: number, spaces: number) => {
      const plural = new Intl.PluralRules("fr-FR");
      return `${contacts} ${plural.select(contacts) === "one" ? "ami" : "amis"}, ${spaces} Spaces`;
    },
    notNow: "Pas maintenant",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `Une sauvegarde plus récente de ce compte existe (version ${newer}). Cette copie est plus ancienne : l'installer ramène un état antérieur.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "Ces personnes ont répondu comme tes amis",
      lead: "Coche les personnes que tu veux retrouver comme amis. Seules elles reçoivent une demande d'ami, les autres rien.",
      send: "Envoyer les demandes d'ami",
    },
    unused: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? "1 appareil n'a pas été vu depuis un moment et peut encore lire les nouveaux messages."
        : `${count} appareils n'ont pas été vus depuis un moment et peuvent encore lire les nouveaux messages.`;
    },
    unusedWhere: "Retire-le sur un appareil avec tes mots de récupération.",
    review: "Vérifier",
    stillUse: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Je l'utilise encore" : "Je les utilise encore";
    },
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Demander à un ami",
    ask: {
      title: "Restaurer depuis un ami",
      lead: "Demande à un ami de confiance qui garde ta sauvegarde : saisis son code d'ami ou choisis-le.",
      codeLabel: "Code d'ami",
      friendsLabel: "Tes amis",
      send: "Demander",
      connecting: (name: string | null) => (name === null ? "Connexion à ton ami…" : `Connexion à ${name}…`),
      found: (name: string | null) => (name === null ? "Ta sauvegarde a été trouvée" : `${name} a ta sauvegarde`),
      restoring: "Restauration de tes amis et de tes Spaces…",
      back: (contacts: number, spaces: number) => {
        const plural = new Intl.PluralRules("fr-FR");
        return `${contacts} ${plural.select(contacts) === "one" ? "ami" : "amis"}, ${spaces} Spaces sont revenus.`;
      },
      reason: {
        incomplete: "Certains éléments n’ont pas encore pu être restaurés. La copie chiffrée est conservée. Réessaie après la synchronisation de tes appareils.",
        no_copy: "Cet ami ne garde pas ta sauvegarde. Essaie un autre ami.",
        unreachable: "Impossible de joindre cet ami. Demande-lui d'ouvrir Yappers, puis réessaie.",
        invalid_code: "Ce code n'a pas fonctionné. Vérifie-le ou essaie un autre ami.",
        needs_unlock: "Ta sauvegarde a été trouvée. Déverrouille pour la restaurer.",
      } as Record<string, string>,
      settingsEntry: "Récupérer ma sauvegarde",
      // Owner request 2026-11-06: a friend's copy on a working device adds only what is missing.
      merge: {
        title: "Ajouter ce qui manque ?",
        description: "Seul ce qui manque à cet appareil vient de la sauvegarde, et rien ici n'est supprimé. Les amis que tu as retirés et les Spaces que tu as quittés depuis restent ainsi.",
        confirm: "Ajouter ce qui manque",
        keptBy: "Gardée par",
        friends: "Amis",
        spaces: "Spaces",
        settings: "Réglages",
        nothingTitle: "Rien de nouveau dans cette sauvegarde",
        nothingDetail: "Cet appareil a déjà tout.",
        added: (friends: number, spaces: number, settings: number) => {
          const plural = new Intl.PluralRules("fr-FR");
          const parts = [
            friends > 0
              ? `${friends} ${plural.select(friends) === "one" ? "ami" : "amis"}`
              : null,
            spaces > 0 ? `${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}` : null,
            settings > 0
              ? `${settings} ${plural.select(settings) === "one" ? "réglage" : "réglages"}`
              : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Sauvegarde fusionnée" : `Ajouté : ${parts.join(", ")}`;
        },
      },
      summary: {
        searching: "Recherche toujours en cours avec tes amis",
        restoring: "Restauration…",
        waiting: "Trouvée, en attente de toi",
        restored: "Restaurée",
        not_found: "Pas encore trouvée",
      },
    },
  },
  orbitLabel: "Orbite des connexions : cet appareil au centre, chaque connexion sur sa propre orbite",
  orbitRelayVia: (host: string) => `Relais · ${host}`,
  orbitDirect: "Directe",
  orbitOffline: "Hors ligne",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Serveur relais · ${host}`,
  networkThisDevice: "Cet appareil",
  networkDevice: "Appareil",
  networkHomeRelay: "Relais principal",
  networkPrivacy: "Mode privé",
  networkPrivacyState: (on: boolean) => on ? "Activé" : "Désactivé",
  networkLinks: "Connexions",
  networkLinksValue: (direct: number, relayed: number) => `${direct} directes · ${relayed} via relais`,
  activityTitle: "Activité",
  mapInfoLabel: "À propos de la carte des appareils",
  hudYou: "Vous",
  hudAbstract: "Lieux abstraits · aucune IP",
  legendDirect: "Directe",
  legendRelay: "Via un relais",
  logTyping: "écrit",
  error: (code: string): string => commandErrorMessage("fr", code, "devices.error"),
} as const;
