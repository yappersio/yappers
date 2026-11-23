// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Proper names stay English unless explicitly localized;
// a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Ciudades de día.",
    },
    night: {
      name: "Night Transit",
      description: "Estaciones de neón.",
    },
    lens: {
      name: "Aperture",
      description: "Escenas tras la lente.",
    },
    horizon: {
      name: "Horizon",
      description: "Ciudades y faros.",
    },
    pixel: {
      name: "Pixel City",
      description: "Cada Space, un hito.",
    },
    relay: {
      name: "Relay",
      description: "Cartel en lima y negro.",
    },
    terminal: {
      name: "Threshold",
      lang: "en",
      description: "Planetas de dos colores y un espacio de trabajo tranquilo.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Atardecer" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Grafito" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Noche" },
    "relay-dark": { name: "Relay" },
    "terminal-dark": { name: "Threshold", lang: "en" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Elige tu experiencia",
  experienceGroupLabel: "Experiencia",
  schemeTagBoth: "Claro · Oscuro",
  schemeTagDarkOnly: "Siempre oscuro",
  dayTag: "Modo claro",
  nightTag: "Modo oscuro",
  activeTag: "Ahora",
  schemeLabel: "Claro u oscuro",
  schemeLight: "Claro",
  schemeDark: "Oscuro",
  schemeSystem: "Dispositivo",
  pairingLine: (day: string, night: string) => `${day} en modo claro, ${night} en modo oscuro`,
  dayNightSwitch: "Aspecto distinto en modo oscuro",

  dayLookLabel: "En modo claro",
  nightLookLabel: "En modo oscuro",
  lookPlaceholder: "Elige un aspecto",
  preparing: (name: string) => `Preparando ${name}…`,
  applied: (name: string) => `${name} aplicado`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Apariencia",
  description: "Cómo se ve Yappers en este dispositivo.",
  onlyThisDevice: "Solo en este dispositivo",
  keepChanges: "Mantener cambios",
  cancelPreview: "Cancelar",
  saveFailed: "No se pudo guardar la apariencia en este dispositivo.",
  loadFailed: "No se pudo cargar la apariencia.",
  loadFailedDetail: "Inténtalo de nuevo. Si sigue fallando, recarga Yappers.",
  reload: "Recargar",

  materialGlass: "Cristal",
  materialTinted: "Tintado",
  materialSolid: "Sólido",

  motionSystem: "Sistema",
  motionFull: "Completo",
  motionReduced: "Reducido",
  portalsFull: "Completas",
  portalsQuick: "Rápidas",
  portalsOff: "Desactivadas",

  ambientOn: "Activados",
  ambientLow: "Bajos",
  ambientOff: "Desactivados",

  theme: {
    title: "Tema",
    description: "Un cambio de colores de un diseño. El diseño en sí sigue integrado.",
    installed: "Tema instalado",
    none: "Ninguno. Se usan los colores propios del diseño.",
    by: (author: string) => `de ${author}`,
    layout: (look: string) => `Diseño: ${look}`,
    inactive: (look: string) => `Solo en ${look}`,
    previewing: (name: string) => `Vista previa de ${name}`,
    import: "Importar tema…",
    chooseFile: "Elegir archivo de tema…",
    importHint: "Elige un archivo de tema JSON de alguien en quien confíes.",
    export: "Exportar tema",
    remove: "Quitar tema",
    builtIn: "Ajustes predefinidos de Threshold",
    builtInHint: "Temas de datos integrados en el diseño Threshold.",
    presetNames: {
      classic: "Clásico", amber: "Ámbar", phosphor: "Fósforo",
      ice: "Azul hielo", inverted: "Invertido",
    },
    installTitle: "¿Instalar este tema?",
    installBody: (name: string, author: string, look: string) =>
      `“${name}” de ${author} se guardará en este dispositivo para el diseño ${look}.`,
    installAction: "Instalar tema",
    removeTitle: "¿Quitar este tema?",
    removeBody: "Volverán los colores propios del diseño. Puedes importar el tema de nuevo más tarde.",
    removeAction: "Quitar tema",
    removedToast: "Tema quitado.",
    exportedToast: "Tema exportado.",
    exportFailed: "No se pudo exportar el tema.",
    previewFailed: "No se pudo previsualizar el tema.",
    saveFailed: "No se pudo guardar el tema en este dispositivo.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `El archivo de tema supera los ${kb} KB.`,
      json: "El archivo no es JSON válido.",
      shape: "El archivo no es un tema de Yappers.",
      format: "Este formato de tema no es compatible.",
      name: "El nombre del tema debe tener entre 1 y 64 caracteres.",
      author: "El nombre del autor debe tener entre 1 y 64 caracteres.",
      base: "El diseño que indica este tema no está disponible.",
      scheme: "La elección de claro u oscuro del tema no es válida.",
      look: "Ese diseño no tiene esa versión clara u oscura.",
      colours: "La lista de colores no es válida.",
      empty: "El tema no define ningún color ni decisión de estructura.",
      token: (token: string) => `Color desconocido: ${token}.`,
      value: (token: string) => `${token} no es un valor válido para su tipo.`,
      forbidden: (token: string) => `${token} usa un valor que Yappers no permite.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground} sobre ${background} da ${ratio}:1; se necesita al menos ${floor}:1.`,
      cycle: (token: string) => `${token} se refiere a sí mismo.`,
      structure: (key: string) => `Decisión de estructura no válida: ${key}.`,
    },
  },
  densityComfortable: "Cómoda",
  densityCompact: "Compacta",
} as const;
