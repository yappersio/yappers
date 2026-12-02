// Presence and typing (test round 1, T29d and T29e): the typing line above a
// Space channel's composer, and this device's two choices in Settings >
// Privacy. Both choices apply to this device only (ADR 0055 decisions 64 and
// 67), which the words say wherever they could be read the other way.

export const presenceMessages = {
  /**
   * The typing line is assembled around the names, which it draws bold:
   * `<name>` + `one`, `<name>` + `and` + `<name>` + `two`, or `<name>` + `comma` + `<name>` + `and` +
   * `<name>` + `two`; more than three typers are not named.
   */
  typing: {
    one: " écrit…",
    comma: ", ",
    and: " et ",
    two: " écrivent…",
    several: "Plusieurs personnes écrivent…",
  },
  activity: {
    playing: (name: string) => `Joue à ${name}`,
    listening: (name: string) => `Écoute ${name}`,
    using: (name: string) => `Sur ${name}`,
  },
  activitySettings: {
    title: "Statut d'activité",
    description: "Cet appareil uniquement. Désactivé par défaut.",
    master: "Partager ce que je fais",
    masterDescription:
      "Compare les jeux et applications en cours à une petite liste intégrée toutes les quelques secondes.",
    privacy:
      "Seuls le nom de l'application correspondante, son type et son heure de début quittent cet appareil. Ta liste de processus, jamais.",
    shareWith: "Partager avec",
    everyone: "Toutes les personnes avec qui je partage ma présence",
    friends: "Mes amis uniquement",
    friendsDescription:
      "Uniquement les Space dont tous les autres membres actuels sont des amis acceptés.",
    spaces: "Des Space choisis",
    chooseSpaces: "Choisir des Space",
    music: "Afficher la musique",
    musicDescription:
      "Lit la session multimédia du système. macOS n'a pas d'API publique Now Playing : la musique n'y est donc pas détectée.",
    hidden: "Applications masquées",
    hiddenDescription: "Une application masquée n'est jamais partagée, même en cours d'exécution.",
    noHidden: "Rien n'est masqué.",
    custom: "Tes applications",
    customDescription:
      "Ajoute une application inconnue du catalogue par son exécutable ou son nom d'application.",
    customExecutable: "Exécutable ou nom d'application",
    customName: "Nom affiché",
    customKind: "Type",
    customPlaying: "Jeu",
    customUsing: "Application",
    addApp: "Ajouter l'application",
    removeApp: (name: string) => `Retirer ${name}`,
    preview: "Aperçu en direct",
    previewDescription: "Ce que les autres voient maintenant.",
    previewNothing: "Rien pour le moment.",
    previewOff: "Le partage d'activité est désactivé.",
    checkNow: "Vérifier maintenant",
    lastChecked: (time: string) => `Vérifié ${time}`,
    mobileUnavailable:
      "La détection tourne sur ordinateur. Les téléphones peuvent afficher ce que les autres partagent et définir un statut manuel dans le profil.",
    invalidExecutable: "Saisis l'exécutable ou le nom d'application.",
    invalidName: "Saisis un nom affiché.",
    invalidTooLong: "Cette entrée est trop longue.",
    tooManyApps: "Retire une application avant d'en ajouter une autre.",
    loadFailedTitle: "Ces réglages n'ont pas pu être chargés",
    loadFailed: "Les réglages d'activité de cet appareil n'ont pas pu être lus.",
    saveFailedTitle: "Ce changement n'a pas été enregistré",
    saveFailed: "Le partage d'activité est peut-être désactivé ou inchangé.",
  },
  settings: {
    groupTitle: "Présence et saisie",
    groupDescription: "Uniquement cet appareil.",
    shareStatus: "Afficher quand je suis en ligne",
    shareStatusDescription:
      "Les membres des Spaces voient quand tu es en ligne et ta dernière activité.",
    typingIndicators: "Indicateurs de saisie",
    typingIndicatorsDescription:
      "Vois quand les autres écrivent, et laisse-les te voir.",
    hiddenNote:
      "Les personnes connectées directement peuvent quand même voir que tu es en ligne.",
    loadFailedTitle: "Impossible de charger ces réglages",
    loadFailed: "Impossible de lire les réglages de présence de cet appareil.",
    saveFailedTitle: "Ce changement n'a pas été enregistré",
    saveFailedApplied: "Il s'applique jusqu'au redémarrage de Yappers.",
    saveFailedUnchanged: "Rien n'a été modifié.",
    saveFailedUnknown: "Ces interrupteurs peuvent être périmés. Rouvre cette page.",
  },
} as const;
