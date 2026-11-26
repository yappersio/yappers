import { commandErrorMessage } from "../../commandErrors";
// Catalog of the shell core (design-system 9): title strip, window controls
// and menu, system navigation, switcher, identity strip, status pill and
// shortcuts. Owned by P2A.

export const shellMessages = {
  /** Route names: the system navigation, the nav column's name and a portal's origin label. */
  routes: {
    workspaces: "Canvas",
    home: "Accueil",
    people: "Personnes",
    messages: "Messages",
    spaces: "Spaces",
    devices: "Appareils",
    activity: "Activité",
    settings: "Réglages",
  },
  regions: {
    banner: "Yappers",
    sysnav: "Yappers",
    switcher: "Spaces",
  },
  sysnav: {
    more: "Plus",
    peopleAttention: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? `Personnes, 1 demande en attente`
        : `Personnes, ${count} demandes en attente`;
    },
    messagesUnread: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Messages, 1 non lu" : `Messages, ${count} non lus`;
    },
    settings: "Réglages",
  },
  search: {
    label: "Rechercher",
  },
  status: {
    online: "En ligne",
    starting: "Démarrage\u2026",
    waiting: "Aucun compte",
    offline: "Hors ligne",
    networkError: "Erreur réseau",
    notConfigured: "Non configuré",
    refreshing: "Actualisation",
    storageLimited: "Stockage limité",
    storageLimitedDetail:
      "Le stockage nécessite ton attention ; ce qui est ici reste lisible.",
    refreshFailed: "L'état n'a pas pu être actualisé.",
    openActivity: (state: string) => `${state}. Ouvrir l'activité réseau`,
    node: (id: string) => `Nœud ${id}`,
    jumping: (from: string, to: string) => `Saut ${from} -> ${to}`,
    jumpingSpoken: (from: string, to: string) => `Saut de ${from} vers ${to}`,
    paths: (direct: number, relayed: number) => `${direct} direct \u00b7 ${relayed} relais`,
  },
  window: {
    menu: "Fenêtre",
    minimize: "Réduire",
    maximize: "Agrandir",
    restore: "Restaurer",
    close: "Fermer",
  },
  drawer: {
    open: "Ouvrir la navigation",
    close: "Fermer la navigation",
  },
  switcher: {
    error: "Impossible de charger les Spaces.",
    retry: "Réessayer",
    create: "Nouveau Space",
    join: "Rejoindre avec un code ou un lien",
    addSpace: "Ajouter un Space",
    addSpaceCreateDescription: "Créez votre propre Space",
    addSpaceJoin: "Rejoindre un Space",
    addSpaceJoinDescription: "Lien ou code d'invitation",
    unread: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} non lu` : `${count} non lus`;
    },
    voiceLive: "vocal connecté",
    refreshing: "actualisation",
    owner: "propriétaire",
    syncingSpace: "Synchronisation du Space",
    syncing: {
      connecting: "synchronisation",
      noPeerReachable: "en attente d'un membre en ligne",
      unreachable: "synchronisation impossible",
    },
    spaceItem: (name: string, facts: readonly string[]) =>
      facts.length === 0 ? name : `${name}, ${facts.join(", ")}`,
    groupItem: (name: string, count: number) => `${name}, groupe de ${count}`,
    itemMenu: (name: string) => `Actions pour ${name}`,
    pin: "Épingler",
    unpin: "Désépingler",
    moveEarlier: "Déplacer plus haut",
    moveLater: "Déplacer plus bas",
    moveToGroup: "Déplacer dans un groupe",
    newGroup: "Nouveau groupe",
    removeFromGroup: "Retirer du groupe",
    renameGroup: "Renommer le groupe",
    leaveSpace: "Quitter le Space",
    leaveFailed: (_code: string) => commandErrorMessage("fr", _code, "shell.leaveFailed"),
    layoutFailed: "Impossible d'enregistrer l'ordre du sélecteur sur cet appareil.",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
    unread: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} non lu` : `${count} non lus`;
    },
    voiceHere: "Tu es en vocal ici",
    owner: "Tu possèdes ce Space",
  },
  spaceHeader: {
    members: (count: number, formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${formatted} membre` : `${formatted} membres`;
    },
    online: (formatted: string) => `${formatted} en ligne`,
    syncing: {
      connecting: "Synchronisation",
      noPeerReachable: "En attente d'un membre en ligne",
      unreachable: "Synchronisation impossible",
    },
    retry: "Réessayer",
  },
  /** 0.0.1 test #75: a Space this device is still fetching -- its status dialog, menu and actions. */
  syncingSpace: {
    state: {
      connecting: "Synchronisation…",
      noPeerReachable: "En attente d'un membre en ligne",
      unreachable: "Synchronisation impossible",
    },
    step: {
      connecting: "Récupération de ce Space auprès d'un membre.",
      noPeerReachable: "En attente d'un membre en ligne",
      unreachable: "Synchronisation impossible",
    },
    lastTried: (ago: string) => `Dernière tentative ${ago}`,
    lastTriedNow: "Dernière tentative à l'instant",
    notTried: "Pas encore tenté",
    members: (count: number, formatted: string) => {
      if (count === 0) return "Aucun membre connu pour l'instant";
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? `${formatted} membre peut le partager`
        : `${formatted} membres peuvent le partager`;
    },
    status: "État de la synchro",
    retry: "Réessayer",
    retrying: "Nouvelle tentative",
    retryFailed: (code: string) => commandErrorMessage("fr", code),
    leaveTitle: (name: string) => `Quitter ${name} ?`,
    leaveDetail: "Il quitte tes Spaces sur tous tes appareils. Une invitation te fera revenir.",
    left: "Space quitté",
    leaveFailed: (code: string) => commandErrorMessage("fr", code, "shell.leaveFailed"),
  },
  /** The link maps of Open Sky, Aperture and the default: how each node is reached, for the list read aloud. */
  linkMap: {
    pathDirect: "direct",
    pathRelayed: "via un relais",
    pathConnecting: "connexion",
    pathOnline: "en ligne, sans lien actif",
    yourDevice: "ton appareil",
  },
  identity: {
    label: "Ton compte",
    thisDevice: "Cet appareil",
    noProfile: "Configure ton profil",
    online: "En ligne",
    offline: "Hors ligne",
    appearOffline: "Apparaître hors ligne",
    deviceOnly: "Uniquement cet appareil",
    statusUnknown: "Statut indisponible",
    changeStatus: (status: string) => `${status}. Changer le statut`,
    retryStatus: "Réessayer le statut",
    mute: "Couper le micro",
    deafen: "Couper le son",
    settings: "Réglages",
    loadingFriendCode: "Chargement du code d'ami\u2026",
    gettingFriendCode: "Obtention du code d'ami\u2026",
    getFriendCode: "Obtenir un code d'ami",
    retryFriendCode: "Réessayer le code d'ami",
    copyFriendCode: (code: string) => `Copier le code d'ami ${code}`,
    copyingFriendCode: "Copie du code d'ami\u2026",
    friendCodeHidden: "Code d'ami masqué pendant un partage d'écran",
    friendCodeCopied: "Code d'ami copié",
    friendCodeCopyFailed: "Impossible de copier le code d'ami.",
    friendCodeGetFailed: "Impossible de créer le code d'ami. Réessaie.",
  },
  voiceChip: {
    open: (place: string) => `Vocal : ${place}. Ouvrir le panneau vocal`,
    mute: "Couper le micro",
    unmute: "Activer le micro",
    leave: "Se déconnecter",
  },
  context: {
    show: "Afficher les détails",
    hide: "Masquer les détails",
    resize: "Redimensionner les détails",
    close: "Fermer les détails",
    fallback: "Détails",
  },
  shortcuts: {
    title: "Raccourcis clavier",
    description: "Les mêmes touches fonctionnent dans toutes les ambiances.",
    groups: {
      navigation: "Navigation",
      messages: "Messages",
      voice: "Vocal",
      general: "Général",
    },
    items: {
      palette: "Ouvrir la palette de commandes",
      search: "Rechercher dans l'endroit actuel",
      previousSpace: "Space précédent",
      nextSpace: "Space suivant",
      spaceByNumber: "Space 1 à 9 dans l'ordre du sélecteur",
      previousChannel: "Salon précédent",
      nextChannel: "Salon suivant",
      previousUnread: "Salon précédent avec des messages non lus",
      nextUnread: "Salon suivant avec des messages non lus",
      nextRegion: "Région suivante",
      previousRegion: "Région précédente",
      newestToast: "Notification la plus récente",
      settings: "Réglages",
      lock: "Verrouiller Yappers",
      shortcuts: "Raccourcis clavier",
      windowMenu: "Menu Fenêtre",
      contextMenu: "Menu de l'élément sélectionné",
      closeLayer: "Fermer, annuler ou effacer",
      editLast: "Modifier ton dernier message, dans un champ vide",
      sharedContent: "Médias, fichiers et liens partagés de cette conversation",
      mute: "Couper le micro",
      deafen: "Couper le son",
      pushToTalk: "Appuyer pour parler, tant que la touche est tenue",
    },
    range: (from: string, to: string) => `${from} à ${to}`,
  },
  keys: {
    ctrl: "Ctrl",
    alt: "Alt",
    shift: "Maj",
    names: {
      ArrowUp: "Haut",
      ArrowDown: "Bas",
      ArrowLeft: "Gauche",
      ArrowRight: "Droite",
      Escape: "Échap",
      " ": "Espace",
      k: "K",
      f: "F",
      l: "L",
      m: "M",
      d: "D",
      "`": "Accent grave",
    },
  },
  notFound: {
    title: "Destination indisponible",
    detail:
      "Elle a peut-être été retirée ou n'est pas prise en charge ici.",
    home: "Retour à l'accueil",
  },
  routeError: {
    title: "Impossible d'ouvrir cette vue",
    detail: "Un problème est survenu. Tes données sont inchangées.",
    reload: "Recharger cette vue",
  },
} as const;
