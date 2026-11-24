// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Proper names stay English unless explicitly localized;
// a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Tageslichtstädte durch runde Fenster.",
    },
    night: {
      name: "Night Transit",
      description: "Bahnhöfe an Neon-Transitlinien zur blauen Stunde.",
    },
    lens: {
      name: "Aperture",
      description: "Ruhige Szenen in Kameraobjektiven gerahmt.",
    },
    horizon: {
      name: "Horizon",
      description: "Städte auf einem Globus, Leuchtfeuer am Horizont.",
    },
    pixel: {
      name: "Pixel City",
      description: "Pixel-Skyline, in der jeder Space ein Wahrzeichen ist.",
    },
    relay: {
      name: "Relay",
      description: "Signaltüren und Plakattypografie, Limette auf Schwarz.",
    },
    terminal: {
      name: "Threshold",
      lang: "en",
      description: "Zweifarbige Planeten und ein ruhiger Arbeitsbereich.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Dämmerung" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Graphit" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Nacht" },
    "relay-dark": { name: "Relay" },
    "terminal-dark": { name: "Threshold", lang: "en" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Wähle dein Erlebnis",
  experienceGroupLabel: "Erlebnis",
  schemeTagBoth: "Hell · Dunkel",
  schemeTagDarkOnly: "Immer dunkel",
  dayTag: "Heller Modus",
  nightTag: "Dunkler Modus",
  activeTag: "Jetzt",
  schemeLabel: "Hell oder dunkel",
  schemeLight: "Hell",
  schemeDark: "Dunkel",
  schemeSystem: "Gerät",
  pairingLine: (day: string, night: string) => `${day} im hellen Modus, ${night} im dunklen Modus`,
  dayNightSwitch: "Anderer Look im dunklen Modus",

  dayLookLabel: "Im hellen Modus",
  nightLookLabel: "Im dunklen Modus",
  lookPlaceholder: "Wähle einen Look",
  preparing: (name: string) => `${name} wird vorbereitet…`,
  applied: (name: string) => `${name} angewendet`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Darstellung",
  description: "Wie Yappers auf diesem Gerät aussieht.",
  onlyThisDevice: "Nur auf diesem Gerät",
  keepChanges: "Änderungen behalten",
  cancelPreview: "Abbrechen",
  saveFailed: "Die Darstellung konnte auf diesem Gerät nicht gespeichert werden.",
  loadFailed: "Die Darstellung konnte nicht geladen werden.",
  loadFailedDetail: "Versuche es erneut. Wenn es weiter fehlschlägt, lade Yappers neu.",
  reload: "Neu laden",

  materialGlass: "Glas",
  materialTinted: "Getönt",
  materialSolid: "Massiv",

  motionSystem: "System",
  motionFull: "Voll",
  motionReduced: "Reduziert",
  portalsFull: "Voll",
  portalsQuick: "Schnell",
  portalsOff: "Aus",

  ambientOn: "An",
  ambientLow: "Niedrig",
  ambientOff: "Aus",

  theme: {
    title: "Theme",
    description: "Eine Umfärbung eines Layouts. Das Layout selbst bleibt eingebaut.",
    installed: "Installiertes Theme",
    none: "Keins. Die eigenen Farben des Layouts werden verwendet.",
    by: (author: string) => `von ${author}`,
    layout: (look: string) => `Layout: ${look}`,
    inactive: (look: string) => `Nur bei ${look}`,
    previewing: (name: string) => `${name} wird in der Vorschau angezeigt`,
    import: "Theme importieren…",
    chooseFile: "Theme-Datei auswählen…",
    importHint: "Wähle eine JSON-Theme-Datei von jemandem, dem du vertraust.",
    export: "Theme exportieren",
    remove: "Theme entfernen",
    builtIn: "Threshold-Voreinstellungen",
    builtInHint: "Eingebaute Datenthemes für das Layout Threshold.",
    presetNames: {
      classic: "Klassisch", amber: "Bernstein", phosphor: "Phosphor",
      ice: "Eisblau", inverted: "Invertiert",
    },
    installTitle: "Dieses Theme installieren?",
    installBody: (name: string, author: string, look: string) =>
      `„${name}“ von ${author} wird auf diesem Gerät für das Layout ${look} gespeichert.`,
    installAction: "Theme installieren",
    removeTitle: "Dieses Theme entfernen?",
    removeBody: "Die eigenen Farben des Layouts kommen zurück. Du kannst das Theme später erneut importieren.",
    removeAction: "Theme entfernen",
    removedToast: "Theme entfernt.",
    exportedToast: "Theme exportiert.",
    exportFailed: "Das Theme konnte nicht exportiert werden.",
    previewFailed: "Das Theme konnte nicht in der Vorschau angezeigt werden.",
    saveFailed: "Das Theme konnte auf diesem Gerät nicht gespeichert werden.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `Die Theme-Datei ist größer als ${kb} KB.`,
      json: "Die Datei ist kein gültiges JSON.",
      shape: "Die Datei ist kein Yappers-Theme.",
      format: "Dieses Theme-Format wird nicht unterstützt.",
      name: "Der Theme-Name muss 1–64 Zeichen lang sein.",
      author: "Der Name des Autors muss 1–64 Zeichen lang sein.",
      base: "Das Layout, das dieses Theme nennt, ist nicht verfügbar.",
      scheme: "Die Hell-/Dunkel-Wahl des Themes ist ungültig.",
      look: "Dieses Layout hat keine solche helle oder dunkle Version.",
      colours: "Die Farbliste ist ungültig.",
      empty: "Das Theme legt keine Farbe und keine strukturelle Wahl fest.",
      token: (token: string) => `Unbekannte Farbe: ${token}.`,
      value: (token: string) => `${token} ist kein gültiger Wert für seinen Typ.`,
      forbidden: (token: string) => `${token} verwendet einen Wert, den Yappers nicht erlaubt.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground} auf ${background} ist ${ratio}:1; mindestens ${floor}:1 ist nötig.`,
      cycle: (token: string) => `${token} verweist auf sich selbst.`,
      structure: (key: string) => `Ungültige strukturelle Wahl: ${key}.`,
    },
  },
  densityComfortable: "Komfortabel",
  densityCompact: "Kompakt",
} as const;
