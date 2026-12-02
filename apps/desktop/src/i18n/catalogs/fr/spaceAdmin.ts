// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Journal de modération",
    description: "Actions de modération vues sur cet appareil.",
    refresh: "Actualiser",
    loading: "Lecture des enregistrements locaux…",
    unavailable: "Tu ne peux pas voir l'historique de modération.",
    failed: "Impossible de lire l'historique de modération.",
    emptyPage: "Aucun enregistrement visible sur cette page.",
    partial: "Seule une partie de l'historique est affichée. Il peut y en avoir plus.",
    stale: "De nouveaux enregistrements ont pu arriver. Actualise pour recommencer.",
    next: "Enregistrements suivants",
    captured: "Lu sur cet appareil",
    authorTime: "Heure indiquée par l'auteur",
    account: "Compte",
    targetAccount: "Compte cible",
    channel: "Salon",
    targetRecord: "ID de l'enregistrement cible",
    role: "Rôle",
    record: "ID de l'enregistrement",
    statuses: {
      effective: "Effectif",
      without_effect: "Sans effet",
      held: "En attente"
    },
    reasons: {
      rules_without_effect: "Les règles actuelles ne donnent aucun effet à cet enregistrement.",
      awaiting_evidence: "En attente des détails manquants.",
      invalid_target: "La cible ne respecte pas les règles de cette action."
    },
    void: "Annuler",
    voidTitle: "Annuler ce changement ?",
    voidDetail: "Tout ce que ce changement a retiré revient pour tous les membres, comme s’il n’avait jamais eu lieu.",
    voidConfirm: "Annuler le changement",
    actions: {
      message_deleted: "Suppression de message",
      member_kicked: "Exclusion d'un membre",
      member_banned: "Bannissement d'un membre",
      member_unbanned: "Débannissement d'un membre",
      space_updated: "Changement des réglages du Space",
      space_archived: "Changement d'archivage du Space",
      channel_created: "Création de salon",
      channel_updated: "Changement des réglages d'un salon",
      channel_archived: "Changement d'archivage d'un salon",
      channel_access_changed: "Changement d'accès à un salon",
      category_created: "Création de catégorie",
      category_updated: "Changement de catégorie",
      category_archived: "Changement d'archivage d'une catégorie",
      role_created: "Création de rôle",
      role_updated: "Changement de rôle",
      role_deleted: "Suppression de rôle",
      role_assigned: "Attribution de rôle",
      role_unassigned: "Retrait de rôle",
      admin_appointed: "Nomination d'admin",
      admin_removed: "Retrait d'admin",
      ownership_offered: "Offre de propriété",
      ownership_accepted: "Propriété acceptée",
      ownership_offer_closed: "Offre de propriété fermée",
      word_filter_changed: "Changement du filtre de mots",
      member_purged: "Suppression des messages d'un membre",
      content_pruned: "Suppression d'anciens messages",
      slow_mode_set: "Changement du mode lent",
      new_member_wait_set: "Changement de l'attente des nouveaux membres",
      sound_added: "Son ajouté",
      sound_updated: "Changement de son",
      sound_removed: "Son retiré",
      permissions_changed: "Changement de permissions",
      loss_voided: "Changement annulé par le propriétaire",
      member_timed_out: "Exclusion temporaire d'un membre",
      member_timeout_lifted: "Exclusion temporaire levée",
      space_locked_down: "Changement du verrouillage",
      join_guard_set: "Changement de la limite d'arrivées",
      onboarding_set: "Changement de l'accueil",
      onboarding_disabled: "Accueil désactivé",
      unknown: "Modification"
    },
    timedOutUntil: (until: string) => `Exclusion jusqu'à ${until}`,
    joinGuardLine: (joins: number, minutes: number) =>
      joins === 0 ? "Limite d'arrivées désactivée" : `Au plus ${joins} arrivées par période de ${minutes} minutes`,
    count: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} enregistrement sur cette page` : `${count} enregistrements sur cette page`;
    },
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Membres",
  hereNowTitle: "Ici maintenant",
  peersTitle: "Connexions",
  spaceKicker: "Space",
  membersCount: (total: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(total);
    return plural === "one" ? `${total} membre` : `${total} membres`;
  },
  totalCount: (total: number) => `${total} au total`,
  onlineOf: (online: number, total: number) => `${online} sur ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} en ligne · ${total} au total`,
  ofTotalOnline: (total: number) => `sur ${total} en ligne`,
  onlineCaps: "En ligne",
  membersCaps: "Membres",
  sections: {
    all: "Membres",
    online: "En ligne",
    hereNow: "Ici maintenant",
    away: "Absents",
    offline: "Hors ligne",
    direct: "Direct",
    relayed: "Via relais",
    reachable: "En ligne",
  },
  // Rows: what presence proved, and this device's path.
  you: "Toi",
  youSuffix: "(toi)",
  youTag: "Toi",
  ownStatusHidden: "Statut masqué",
  online: "En ligne",
  offline: "Hors ligne",
  lastSeen: (ago: string) => `Dernière activité ${ago}`,
  lastSeenNow: "Dernière activité à l'instant",
  lastSeenNowShort: "maintenant",
  pathDirect: "direct",
  pathRelayed: "via relais",
  linkDirect: "Direct",
  linkRelay: "Relais",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Trouver un membre",
  findClose: "Arrêter la recherche",
  findClear: "Effacer",
  findPlaceholder: "Nom",
  findNone: "Aucun membre ne porte ce nom.",
  onlyYou: "Tu es seul ici. Invite des personnes depuis le menu du Space.",
  moderationUnavailable: "Les actions sur les membres sont indisponibles",
  // Feet.
  offlineCount: (count: number) => `${count} hors ligne`,
  offlineReach: "Les messages leur parviendront à leur retour",
  showAll: (total: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(total);
    return plural === "one" ? "Afficher le membre" : `Afficher les ${total} membres`;
  },
  showHereNow: "Afficher qui est là",
  botsCount: (count: number) => (count === 1 ? "1 bot" : `${count} bots`),
  membersBreakdown: (total: number, people: number, bots: number) => {
    const plural = new Intl.PluralRules("fr-FR");
    const members = `${total} ${plural.select(total) === "one" ? "membre" : "membres"}`;
    const persons = `${people} ${plural.select(people) === "one" ? "personne" : "personnes"}`;
    return `${members} (${persons} · ${bots === 1 ? "1 bot" : `${bots} bots`})`;
  },
  spaceIdLabel: "ID du Space",
  linkedPeers: (count: number) => {
    if (count === 0) return "Aucun lien actif pour l'instant";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? "Connecté à 1 personne" : `Connecté à ${count} personnes`;
  },
  directCount: (count: number) => `${count} en direct`,
  relayedCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} via un relais` : `${count} via un relais`;
  },
  shelfNote: (direct: number, relayed: number) =>
    `${direct} en direct, ${relayed} via un relais.`,
  waitingForPeers: "En attente de membres.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `Personne de ${space} n'est joignable pour l'instant.` : "Personne n'est joignable pour l'instant.",
  // Moderation.
  banTypePrompt: (name: string) => `Tape ${name} pour bannir la personne.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Catégories",
    joining: "Adhésion",
    requests: "Demandes d'adhésion",
    history: "Historique",
    expressions: "Expressions",
    roles: "Rôles",
    moderation: "Modération",
    safety: "Sécurité",
    members: "Membres",
    sounds: "Sons",
    onboarding: "Accueil",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Propriétaire",
  membersLoading: "Chargement des membres…",
  transferLabel: "Nouveau propriétaire",
  transferHint: "Tu confirmes deux fois avant que quoi que ce soit change.",
  transferPickRequired: "Choisis un membre dans la liste.",
  offerNobody: "Il n'y a personne d'autre dans ce Space à qui le proposer.",
  backdropLabel: "Fond",
  backdropHint: "Uniquement sur cet appareil.",
  removeAvatarTitle: "Retirer l'avatar du Space ?",
  removeAvatarDetail: "Tout le monde verra l'art généré du Space à la place.",
  categoriesCount: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} catégorie` : `${count} catégories`;
  },
  renameCategoryTitle: "Nom de la catégorie",
  renameCategoryAction: (name: string) => `Renommer ${name}`,
  archiveCategoryAction: (name: string) => `Archiver ${name}`,
  archiveCategoryTitle: (name: string) => `Archiver la catégorie ${name} ?`,
  archiveCategoryDetail: "La catégorie disparaît pour tout le monde. Ses salons et messages restent.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Seules les personnes que tu invites par leur nom peuvent rejoindre.";
      case "approval":
        return "Toute personne avec le lien d'adhésion peut demander ; tu approuves chaque demande.";
      case "open":
        return "Toute personne avec le lien d'adhésion rejoint immédiatement.";
    }
  },
  joinLinkLabel: "Lien d'adhésion",
  // Channel settings.
  granteeKinds: { everyone: "tout le monde", role: "rôle", member: "membre" },
} as const;
