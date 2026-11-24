// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Proper names stay English unless explicitly localized;
// a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Des villes de jour aux fenêtres rondes.",
    },
    night: {
      name: "Night Transit",
      description: "Des stations néon à l'heure bleue.",
    },
    lens: {
      name: "Aperture",
      description: "Des scènes calmes vues à travers un objectif.",
    },
    horizon: {
      name: "Horizon",
      description: "Des villes sur un globe, des balises au loin.",
    },
    pixel: {
      name: "Pixel City",
      description: "Une ville en pixels où chaque Space est un repère.",
    },
    relay: {
      name: "Relay",
      description: "Des portes à signal, du lime sur noir.",
    },
    terminal: {
      name: "Threshold",
      lang: "en",
      description: "Deux planètes et un espace de travail calme.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Crépuscule" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Graphite" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Nuit" },
    "relay-dark": { name: "Relay" },
    "terminal-dark": { name: "Threshold", lang: "en" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Choisis ton ambiance",
  experienceGroupLabel: "Ambiance",
  schemeTagBoth: "Clair · Sombre",
  schemeTagDarkOnly: "Toujours sombre",
  dayTag: "Mode clair",
  nightTag: "Mode sombre",
  activeTag: "Maintenant",
  schemeLabel: "Clair ou sombre",
  schemeLight: "Clair",
  schemeDark: "Sombre",
  schemeSystem: "Appareil",
  pairingLine: (day: string, night: string) => `${day} en mode clair, ${night} en mode sombre`,
  dayNightSwitch: "Une autre apparence en mode sombre",

  dayLookLabel: "En mode clair",
  nightLookLabel: "En mode sombre",
  lookPlaceholder: "Choisis une apparence",
  preparing: (name: string) => `Préparation de ${name}…`,
  applied: (name: string) => `${name} appliqué`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Apparence",
  description: "L'apparence de Yappers sur cet appareil.",
  onlyThisDevice: "Uniquement sur cet appareil",
  keepChanges: "Garder les changements",
  cancelPreview: "Annuler",
  saveFailed: "Impossible d'enregistrer l'apparence sur cet appareil.",
  loadFailed: "Impossible de charger l'apparence.",
  loadFailedDetail: "Réessaie. Si ça échoue encore, recharge Yappers.",
  reload: "Recharger",

  materialGlass: "Verre",
  materialTinted: "Teinté",
  materialSolid: "Uni",

  motionSystem: "Système",
  motionFull: "Complètes",
  motionReduced: "Réduites",
  portalsFull: "Complets",
  portalsQuick: "Rapides",
  portalsOff: "Désactivés",

  ambientOn: "Activé",
  ambientLow: "Faible",
  ambientOff: "Désactivé",

  theme: {
    title: "Thème",
    description: "Une recoloration d'une mise en page. La mise en page elle-même reste intégrée.",
    installed: "Thème installé",
    none: "Aucun. Les couleurs de la mise en page sont utilisées.",
    by: (author: string) => `par ${author}`,
    layout: (look: string) => `Mise en page : ${look}`,
    inactive: (look: string) => `Uniquement sur ${look}`,
    previewing: (name: string) => `Aperçu de ${name}`,
    import: "Importer un thème…",
    chooseFile: "Choisir un fichier de thème…",
    importHint: "Choisis un fichier de thème JSON auprès de quelqu'un de confiance.",
    export: "Exporter le thème",
    remove: "Retirer le thème",
    builtIn: "Préréglages Threshold",
    builtInHint: "Thèmes de données intégrés à la mise en page Threshold.",
    presetNames: {
      classic: "Classique", amber: "Ambre", phosphor: "Phosphore",
      ice: "Bleu glacé", inverted: "Inversé",
    },
    installTitle: "Installer ce thème ?",
    installBody: (name: string, author: string, look: string) =>
      `« ${name} » de ${author} sera enregistré sur cet appareil pour la mise en page ${look}.`,
    installAction: "Installer le thème",
    removeTitle: "Retirer ce thème ?",
    removeBody: "Les couleurs de la mise en page reviendront. Tu pourras réimporter le thème plus tard.",
    removeAction: "Retirer le thème",
    removedToast: "Thème retiré.",
    exportedToast: "Thème exporté.",
    exportFailed: "Impossible d'exporter le thème.",
    previewFailed: "Impossible de prévisualiser le thème.",
    saveFailed: "Impossible d'enregistrer le thème sur cet appareil.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `Le fichier de thème dépasse ${kb} Ko.`,
      json: "Le fichier n'est pas un JSON valide.",
      shape: "Ce fichier n'est pas un thème Yappers.",
      format: "Ce format de thème n'est pas pris en charge.",
      name: "Le nom du thème doit contenir 1 à 64 caractères.",
      author: "Le nom de l'auteur doit contenir 1 à 64 caractères.",
      base: "La mise en page indiquée par ce thème n'est pas disponible.",
      scheme: "Le choix clair ou sombre du thème est invalide.",
      look: "Cette mise en page n'a pas de version claire ou sombre.",
      colours: "La liste des couleurs est invalide.",
      empty: "Le thème ne définit ni couleur ni choix de structure.",
      token: (token: string) => `Couleur inconnue : ${token}.`,
      value: (token: string) => `${token} n'est pas une valeur valide pour son type.`,
      forbidden: (token: string) => `${token} utilise une valeur que Yappers n'autorise pas.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground} sur ${background} donne ${ratio}:1 ; il faut au moins ${floor}:1.`,
      cycle: (token: string) => `${token} se réfère à lui-même.`,
      structure: (key: string) => `Choix de structure invalide : ${key}.`,
    },
  },
  densityComfortable: "Confortable",
  densityCompact: "Compacte",
} as const;
