export const commonMessages = {
  appName: "Yappers",
  close: "Fermer",
  back: "Retour",
  details: "Détails",
  save: "Enregistrer",
  cancel: "Annuler",
  retry: "Réessayer",
  loading: "Chargement",
  clear: "Effacer",
  notifications: "Notifications",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Redimensionner le panneau",
  unknownPeer: "Personne inconnue",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Actions de modification du texte",
    undo: "Annuler",
    cut: "Couper",
    copy: "Copier",
    paste: "Coller",
    pasteFailed: "Impossible de coller. Appuie plutôt sur Ctrl+V.",
    selectAll: "Tout sélectionner",
  },
  dialog: {
    discardTitle: "Abandonner les modifications ?",
    discardDescription: "Tes modifications ne sont pas enregistrées.",
    discard: "Abandonner les modifications",
    keepEditing: "Continuer la modification",
  },
  confirm: {
    invalidated: "Cet élément n'existe plus.",
  },
  windowMenu: {
    label: "Fenêtre",
    restore: "Restaurer",
    minimize: "Réduire",
    maximize: "Agrandir",
    close: "Fermer",
  },
  generation: (value: number) => `Génération ${value}`,
  infoTips: {
    relay: {
      label: "Qu'est-ce qu'un serveur relais ?",
      text: "Quand ton appareil ne peut pas joindre quelqu'un directement, un serveur relais fait passer le trafic chiffré. Il ne peut rien lire. Chacun peut faire tourner son propre relais indépendant.",
    },
    spaceRelays: {
      label: "Que sont les serveurs relais d'un Space ?",
      text: "Des serveurs relais que ce Space suggère à ses membres. Tes propres réglages de connexion passent toujours en premier.",
    },
    mailbox: {
      label: "Qu'est-ce que la boîte aux lettres ?",
      text: "Garde tes messages chiffrés pendant que Yappers est fermé et te les remet à ton retour. Elle ne peut pas les lire. Chacun peut faire tourner et utiliser sa propre boîte aux lettres.",
    },
    contribution: {
      label: "Que sont les copies ?",
      text: "Ton appareil garde des copies chiffrées des fichiers de Space que tu ouvres et les transmet à d'autres membres, pour que les fichiers s'ouvrent encore quand leur expéditeur est hors ligne. Les fichiers des messages privés ne sont jamais transmis.",
    },
    privateMode: {
      label: "Qu'est-ce que le mode privé ?",
      text: "Le mode privé fait tout passer par des serveurs relais, pour que personne ne voie ton adresse IP. Les appels et partages d'écran peuvent perdre en qualité. Chacun peut faire tourner son propre relais indépendant.",
    },
    trustedFriend: {
      label: "Qu'est-ce qu'un ami de confiance ?",
      text: "Si tu perds l'accès à tes appareils, tu peux récupérer les sauvegardes que ton ami conserve, après t'être connecté avec tes mots de récupération. Les sauvegardes sont mises à jour régulièrement.",
    },
    trustedPending: {
      label: "En attente de quoi ?",
      text: (name: string) =>
        `Une fois que ${name} t'a aussi ajouté comme ami de confiance, tu peux télécharger tes données depuis tes amis si tu perds l'accès à tes appareils.`,
    },
    mirror: {
      label: "Qu'est-ce qu'un miroir ?",
      text: "Un appareil miroir garde les messages et les fichiers du Space et les sert aux membres, pour que le Space reste disponible quand les autres sont hors ligne.",
    },
    spaceWaker: {
      label: "Que fait le réveil des membres endormis ?",
      text: "Cet appareil surveille les nouvelles activités du Space et demande à la boîte aux lettres de chaque membre endormi un réveil sans contenu. Leur téléphone récupère l'avis et l'affiche lui-même. Seul le propriétaire, un admin ou un miroir d'un Space peut faire ça.",
    },
    cache: {
      label: "Qu'est-ce que le cache ?",
      text: "Les fichiers des autres que tu as ouverts dans des Spaces, gardés sur cet appareil pour s'ouvrir tout de suite la prochaine fois. Les fichiers de tes conversations sont gardés à part.",
    },
    devicePairing: {
      label: "Qu'est-ce que l'association d'appareils ?",
      text: "L'association ajoute un autre téléphone ou ordinateur à ton compte. Tes conversations et tes Spaces suivent, et tu peux le retirer à tout moment.",
    },
    accountId: {
      label: "Qu'est-ce que l'ID de compte ?",
      text: "L'ID permanent de ton compte. Partage-le pour ajouter des amis, configurer tes propres serveurs ou demander de l'aide. Il ne change jamais.",
    },
    theme: {
      label: "Qu'est-ce qu'un thème ?",
      text: "Un fichier de thème recolorie une mise en page intégrée. Il peut changer les couleurs et quelques choix de structure, jamais la mise en page, le comportement ou les surfaces de sécurité de l'appli.",
    },
  },
  units: {
    byte: "o",
    kibibyte: "Ko",
    mebibyte: "Mo",
    gibibyte: "Go",
    tebibyte: "To",
    mebibytesPerSecond: "Mio/s",
    day: "jours",
  },
  fileFilters: {
    zip: "Archive ZIP",
    text: "Texte",
    backup: "Sauvegarde de compte Yappers",
  },
} as const;
