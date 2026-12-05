// Accounts on this device (#156): the switcher in the identity strip, the
// switch status, Settings › Accounts, its rename and remove copy, and the
// routed-wake and startup words the later screens use.

export const accountsMessages = {
  menu: {
    switch: "Changer de compte",
    add: "Ajouter un compte",
    manage: "Gérer les comptes",
  },
  status: {
    switching: (label: string): string => `Passage à ${label}…`,
    preparing: "Préparation du compte…",
    busy: "Ce compte est encore en train de se fermer. Réessaie dans un instant.",
  },
  tip: {
    oneOnline:
      "Un seul compte est en ligne à la fois. Les autres gardent les messages et rattrapent leur retard quand tu y reviens.",
    wait: "Les messages attendent jusqu'à 30 jours pour un compte que tu n'utilises pas.",
  },
  confirm: {
    call: {
      title: "Changer de compte et quitter l'appel ?",
      body: "Ton appel, ton salon vocal ou ton partage d'écran s'arrête d'abord.",
      ok: "Changer",
      cancel: "Rester",
    },
    setup: {
      title: "Changer de compte pendant la configuration ?",
      body: "La configuration s'arrête et reprend quand tu reviens à ce compte.",
    },
  },
  rename: {
    label: "Nom sur cet appareil",
    tip: "Toi seul vois ce nom.",
    toast: "Nom enregistré",
  },
  row: {
    lastUsed: (time: string): string => `Dernière utilisation : ${time}`,
    attention: "Nécessite ton attention",
    setup: "Pas encore configuré",
    unnamed: "Compte sans nom",
    pushWaiting: "Nouvelle activité",
  },
  remove: {
    title: (label: string): string => `Retirer ${label} de cet appareil ?`,
    body:
      "Ses messages et ses clés sur cet appareil sont supprimés. Pour revenir, il te faudra tes mots de récupération ou un autre appareil.",
    ok: "Retirer",
    inactive: "Passe à ce compte pour le retirer.",
    offline: "Impossible de désactiver ses notifications. Le retirer quand même ?",
    toast: "Compte retiré",
    oldData: {
      title: (label: string): string => `Supprimer aussi les anciennes données mises de côté pour ${label} ?`,
      body:
        "Repartir de zéro a mis de côté sur cet ordinateur les données précédentes de ce compte. Retirer le compte supprime aussi ces anciennes données et leurs clés, et Récupérer les données ne pourra plus les lire.",
      ok: "Supprimer aussi les anciennes données",
    },
  },
  section: "Comptes",
  whileInactive: {
    label: "Pendant que tu ne l'utilises pas",
    off: "Désactivé",
    offHint: "Seules les notifications push l'atteignent.",
    light: "Notifications",
    lightHint: "Les messages et les appels arrivent et te préviennent.",
    seeder: "Notifications et partage",
    seederHint:
      "Garde aussi ses Spaces et ses fichiers disponibles pour les autres. Il utilise un peu de bande passante et se met en pause sur batterie ou réseau limité. Il s'affiche en ligne si tu partages ton statut.",
    lockedHint: "Les comptes protégés par un mot de passe d'appli ne reçoivent que les notifications push.",
    unavailableHint: "Seules les notifications push l'atteignent pour l'instant.",
    linkHint: "Les personnes de tes Spaces peuvent voir que ces comptes sont sur le même appareil.",
  },
  startup: {
    other: "Utiliser un autre compte",
    remove: "Retirer ce compte de cet appareil",
  },
  onboarding: {
    back: (label: string): string => `Revenir à ${label}`,
  },
  picker: {
    title: "Choisir un compte",
    lead: "Choisis le compte à ouvrir. Tu reçois quand même les notifications de messages des autres.",
    add: "Ajouter un compte",
    start: "Démarrer",
    autoOpen: "Ouvrir au démarrage",
    autoOpenFor: (label: string): string => `Ouvrir ${label} au démarrage`,
    autoOpenHint: "Ouvre ce compte dès le démarrage de Yappers.",
    empty: "Aucun compte sur cet appareil pour l'instant.",
    unread: (count: number): string => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      if (plural === "one") return `${count} non lu`;
      return `${count} non lus`;
    },
    open: (label: string): string => `Démarrer ${label}`,
  },
  duplicate: "Ce compte est déjà sur cet appareil.",
  notice: {
    activity: (label: string): string => `Nouvelle activité · ${label}`,
    call: (label: string): string => `Appel sur ${label}`,
    other: "Un autre compte a peut-être de nouveaux messages",
  },
  deadhandShortcut: "Fonctionne tant que ce compte est celui utilisé.",
};
