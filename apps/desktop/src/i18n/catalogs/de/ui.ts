// Catalog of the shared primitives (design-system 6.5): accessible names and
// templates every primitive shares ("Show password", "Increase", "n
// results"), fed to components as props -- components never import this
// catalog themselves, callers do. Owned by P1B. Component-specific and
// feature-specific strings stay in their own feature catalogs or, for a
// gallery page's own fixture copy, live locally in that gallery file.

export const uiMessages = {
  field: {
    optional: "Optional",
  },
  secretField: {
    reveal: "Wörter anzeigen",
  },
  numberField: {
    decrement: "Verringern",
    increment: "Erhöhen",
    range: (min: number, max: number) => `Zwischen ${min} und ${max}`,
  },
  searchField: {
    clear: "Suche leeren",
    resultCount: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Ergebnis" : `${count} Ergebnisse`;
    },
  },
  copyField: {
    copy: "Kopieren",
    copied: "Kopiert",
    failed: "Kopieren nicht möglich. Markiere den Text und kopiere ihn stattdessen.",
  },
  tabs: {
    close: (label: string) => `${label} schließen`,
  },
  shortcutRecorder: {
    record: "Tastenkürzel ändern",
    listening: "Drücke eine Taste oder Kombination. Esc bricht ab.",
    clear: "Tastenkürzel entfernen",
    reserved: "Diese Kombination ist reserviert.",
  },
  disclosure: {
    expand: "Ausklappen",
    collapse: "Einklappen",
  },
  divider: {
    today: "Heute",
  },
  toolbar: {
    messageActions: "Nachrichtenaktionen",
  },
} as const;
