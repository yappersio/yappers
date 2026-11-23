// Catalog of the shared primitives (design-system 6.5): accessible names and
// templates every primitive shares ("Show password", "Increase", "n
// results"), fed to components as props -- components never import this
// catalog themselves, callers do. Owned by P1B. Component-specific and
// feature-specific strings stay in their own feature catalogs or, for a
// gallery page's own fixture copy, live locally in that gallery file.

export const uiMessages = {
  field: {
    optional: "Facultatif",
  },
  secretField: {
    reveal: "Afficher les mots",
  },
  numberField: {
    decrement: "Diminuer",
    increment: "Augmenter",
    range: (min: number, max: number) => `Entre ${min} et ${max}`,
  },
  searchField: {
    clear: "Effacer la recherche",
    resultCount: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} résultat` : `${count} résultats`;
    },
  },
  copyField: {
    copy: "Copier",
    copied: "Copié",
    failed: "Impossible de copier. Sélectionne le texte et copie-le.",
  },
  tabs: {
    close: (label: string) => `Fermer ${label}`,
  },
  shortcutRecorder: {
    record: "Changer le raccourci",
    listening: "Appuie sur une touche ou une combinaison. Échap annule.",
    clear: "Effacer le raccourci",
    reserved: "Cette combinaison est réservée.",
  },
  disclosure: {
    expand: "Déplier",
    collapse: "Replier",
  },
  divider: {
    today: "Aujourd'hui",
  },
  toolbar: {
    messageActions: "Actions du message",
  },
} as const;
