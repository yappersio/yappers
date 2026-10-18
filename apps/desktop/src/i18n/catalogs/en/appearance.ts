// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Experience names are proper nouns and stay
// untranslated (owner decision D4); a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Cities in daylight, seen through round windows above the clouds.",
    },
    night: {
      name: "Night Transit",
      description: "Stations on neon transit lines at blue hour.",
    },
    lens: {
      name: "Aperture",
      description: "Quiet scenes framed by a row of camera lenses.",
    },
    horizon: {
      name: "Horizon",
      description: "Cities on a curved globe, beacons on the horizon.",
    },
    pixel: {
      name: "Pixel City",
      description: "A pixel skyline where every Space is a landmark.",
    },
    relay: {
      name: "Relay",
      description: "Signal doors and poster type, lime on black.",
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
  dayNightSwitch: "Use a different look in dark mode",
  dayNightDescription: "Yappers follows Windows light and dark mode.",
  dayNightDeviceDescription: "Yappers follows your device's light and dark mode.",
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
  homePlaceDescription: "The place behind Home, People, Activity, Devices and Settings.",
  materialDescription: "How panels show the place behind them.",
  materialGlass: "Glass",
  materialTinted: "Tinted",
  materialSolid: "Solid",
  motionDeviceDescription: "How much Yappers moves. System follows your device's reduced motion setting.",
  motionSystem: "System",
  motionFull: "Full",
  motionReduced: "Reduced",
  portalsFull: "Full",
  portalsQuick: "Quick",
  portalsOff: "Off",
  ambientDescription: "Drifting clouds, lights and other motion in the background.",
  ambientOn: "On",
  ambientLow: "Low",
  ambientOff: "Off",
  densityDescription: "The height of rows and controls. Text size stays the same.",
  densityComfortable: "Comfortable",
  densityCompact: "Compact",
} as const;
