// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Proper names stay English unless explicitly localized;
// a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Daylight cities through round windows.",
    },
    night: {
      name: "Night Transit",
      description: "Stations on neon transit lines at blue hour.",
    },
    lens: {
      name: "Aperture",
      description: "Quiet scenes framed by camera lenses.",
    },
    horizon: {
      name: "Horizon",
      description: "Cities on a globe, beacons on the horizon.",
    },
    pixel: {
      name: "Pixel City",
      description: "Pixel skyline where each Space is a landmark.",
    },
    relay: {
      name: "Relay",
      description: "Signal doors and poster type, lime on black.",
    },
    terminal: {
      name: "Threshold",
      lang: "en",
      description: "Two-colour planets and a quiet workspace.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Dusk" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Graphite" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Night" },
    "relay-dark": { name: "Relay" },
    "terminal-dark": { name: "Threshold", lang: "en" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Pick your experience",
  experienceGroupLabel: "Experience",
  schemeTagBoth: "Light · Dark",
  schemeTagDarkOnly: "Always dark",
  dayTag: "Light mode",
  nightTag: "Dark mode",
  activeTag: "Now",
  schemeLabel: "Light or dark",
  schemeLight: "Light",
  schemeDark: "Dark",
  schemeSystem: "Device",
  pairingLine: (day: string, night: string) => `${day} in light mode, ${night} in dark mode`,
  dayNightSwitch: "Different look in dark mode",

  dayLookLabel: "In light mode",
  nightLookLabel: "In dark mode",
  lookPlaceholder: "Choose a look",
  preparing: (name: string) => `Preparing ${name}…`,
  applied: (name: string) => `${name} applied`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Appearance",
  description: "How Yappers looks on this device.",
  onlyThisDevice: "Only on this device",
  keepChanges: "Keep changes",
  cancelPreview: "Cancel",
  saveFailed: "Appearance could not be saved on this device.",
  loadFailed: "Appearance couldn't be loaded.",
  loadFailedDetail: "Try again. If it still fails, reload Yappers.",
  reload: "Reload",

  materialGlass: "Glass",
  materialTinted: "Tinted",
  materialSolid: "Solid",

  motionSystem: "System",
  motionFull: "Full",
  motionReduced: "Reduced",
  portalsFull: "Full",
  portalsQuick: "Quick",
  portalsOff: "Off",

  ambientOn: "On",
  ambientLow: "Low",
  ambientOff: "Off",

  theme: {
    title: "Theme",
    description: "A recolour of one layout. The layout itself stays built in.",
    installed: "Installed theme",
    none: "None. The layout's own colours are in use.",
    by: (author: string) => `by ${author}`,
    layout: (look: string) => `Layout: ${look}`,
    inactive: (look: string) => `Only on ${look}`,
    previewing: (name: string) => `Previewing ${name}`,
    import: "Import theme…",
    chooseFile: "Choose theme file…",
    importHint: "Choose a JSON theme file from someone you trust.",
    export: "Export theme",
    remove: "Remove theme",
    builtIn: "Threshold presets",
    builtInHint: "Built-in data themes on the Threshold layout.",
    presetNames: {
      classic: "Classic", amber: "Amber", phosphor: "Phosphor",
      ice: "Ice blue", inverted: "Inverted",
    },
    installTitle: "Install this theme?",
    installBody: (name: string, author: string, look: string) =>
      `“${name}” by ${author} will be saved on this device for the ${look} layout.`,
    installAction: "Install theme",
    removeTitle: "Remove this theme?",
    removeBody: "The layout's own colours will come back. You can import the theme again later.",
    removeAction: "Remove theme",
    removedToast: "Theme removed.",
    exportedToast: "Theme exported.",
    exportFailed: "The theme could not be exported.",
    previewFailed: "The theme could not be previewed.",
    saveFailed: "The theme could not be saved on this device.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `The theme file is larger than ${kb} KB.`,
      json: "The file is not valid JSON.",
      shape: "The file is not a Yappers theme.",
      format: "This theme format is not supported.",
      name: "The theme name must be 1–64 characters.",
      author: "The author name must be 1–64 characters.",
      base: "The layout this theme names is not available.",
      scheme: "The theme's light or dark choice is invalid.",
      look: "That layout has no such light or dark version.",
      colours: "The colour list is invalid.",
      empty: "The theme sets no colour and no structure choice.",
      token: (token: string) => `Unknown colour: ${token}.`,
      value: (token: string) => `${token} is not a valid value for its type.`,
      forbidden: (token: string) => `${token} uses a value Yappers does not allow.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground} on ${background} is ${ratio}:1; at least ${floor}:1 is needed.`,
      cycle: (token: string) => `${token} refers to itself.`,
      structure: (key: string) => `Invalid structure choice: ${key}.`,
    },
  },
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
} as const;
