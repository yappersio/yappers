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
  schemeSystem: "Match Windows",
  schemeSystemDevice: "Device",
  schemeAlwaysDark: "Always dark",
  schemeFollowsWindows: "Changes with Windows light and dark mode",
  schemeFollowsDevice: "Changes with your device's light and dark mode",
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
  autoTunedNote: "Chosen for this device's graphics",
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

  terminalColors: {
    title: "Threshold colours", note: "Ink and paper · only on this device.",
    presets: "Presets", names: { classic: "Classic", amber: "Amber", phosphor: "Phosphor",
      ice: "Ice blue", inverted: "Inverted" },
    ink: "Ink", paper: "Paper", custom: (name: string) => `Custom ${name.toLowerCase()}`,
    hex: "Enter a hex colour, such as #FFCC66.",
    contrast: (ratio: string) => `Not applied: ${ratio}:1 contrast. Choose at least 7:1.`,
    readable: "Readable pair. Preview live; keep changes to save.", preview: "Colour preview",
    sample: "Home", sampleBody: "A quiet place for your conversations.",
  },
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
} as const;
