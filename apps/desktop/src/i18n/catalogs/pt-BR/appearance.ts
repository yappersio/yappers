// Catalog of the theme engine and the experience picker (design-system 2,
// 10.12.3 and 10.13.1): experience and look names, descriptions, scheme
// labels, the day-and-night and picker copy, the performance preferences and
// the switch announcement. Proper names stay English unless explicitly localized;
// a look's variant suffix is translated.

export const appearanceMessages = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Cidades diurnas por janelas redondas.",
    },
    night: {
      name: "Night Transit",
      description: "Estações em linhas de transporte neon na hora azul.",
    },
    lens: {
      name: "Aperture",
      description: "Cenas tranquilas emolduradas por lentes de câmera.",
    },
    horizon: {
      name: "Horizon",
      description: "Cidades em um globo, faróis no horizonte.",
    },
    pixel: {
      name: "Pixel City",
      description: "Horizonte em pixels onde cada Space é um marco.",
    },
    relay: {
      name: "Relay",
      description: "Portas de sinal e cartazes, verde-limão no preto.",
    },
    terminal: {
      name: "Threshold",
      lang: "en",
      description: "Planetas de duas cores e um espaço de trabalho silencioso.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Crepúsculo" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Grafite" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Noite" },
    "relay-dark": { name: "Relay" },
    "terminal-dark": { name: "Threshold", lang: "en" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Escolha sua experiência",
  experienceGroupLabel: "Experiência",
  schemeTagBoth: "Claro · Escuro",
  schemeTagDarkOnly: "Sempre escuro",
  dayTag: "Modo claro",
  nightTag: "Modo escuro",
  activeTag: "Agora",
  schemeLabel: "Claro ou escuro",
  schemeLight: "Claro",
  schemeDark: "Escuro",
  schemeSystem: "Dispositivo",
  pairingLine: (day: string, night: string) => `${day} no modo claro, ${night} no modo escuro`,
  dayNightSwitch: "Visual diferente no modo escuro",

  dayLookLabel: "No modo claro",
  nightLookLabel: "No modo escuro",
  lookPlaceholder: "Escolha um visual",
  preparing: (name: string) => `Preparando ${name}…`,
  applied: (name: string) => `${name} aplicado`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Aparência",
  description: "Como o Yappers aparece neste dispositivo.",
  onlyThisDevice: "Somente neste dispositivo",
  keepChanges: "Manter mudanças",
  cancelPreview: "Cancelar",
  saveFailed: "Não foi possível salvar a aparência neste dispositivo.",
  loadFailed: "Não foi possível carregar a aparência.",
  loadFailedDetail: "Tente de novo. Se continuar falhando, recarregue o Yappers.",
  reload: "Recarregar",

  materialGlass: "Vidro",
  materialTinted: "Colorido",
  materialSolid: "Sólido",

  motionSystem: "Sistema",
  motionFull: "Completo",
  motionReduced: "Reduzido",
  portalsFull: "Completo",
  portalsQuick: "Rápido",
  portalsOff: "Desativado",

  ambientOn: "Ativado",
  ambientLow: "Baixo",
  ambientOff: "Desativado",

  theme: {
    title: "Tema",
    description: "Uma troca de cores de um layout. O layout em si continua integrado.",
    installed: "Tema instalado",
    none: "Nenhum. As cores do próprio layout estão em uso.",
    by: (author: string) => `por ${author}`,
    layout: (look: string) => `Layout: ${look}`,
    inactive: (look: string) => `Somente em ${look}`,
    previewing: (name: string) => `Pré-visualizando ${name}`,
    import: "Importar tema…",
    chooseFile: "Escolher arquivo de tema…",
    importHint: "Escolha um arquivo de tema JSON de alguém em quem você confia.",
    export: "Exportar tema",
    remove: "Remover tema",
    builtIn: "Predefinições do Threshold",
    builtInHint: "Temas de dados integrados no layout Threshold.",
    presetNames: {
      classic: "Clássico", amber: "Âmbar", phosphor: "Fósforo",
      ice: "Azul-gelo", inverted: "Invertido",
    },
    installTitle: "Instalar este tema?",
    installBody: (name: string, author: string, look: string) =>
      `“${name}”, de ${author}, será salvo neste dispositivo para o layout ${look}.`,
    installAction: "Instalar tema",
    removeTitle: "Remover este tema?",
    removeBody: "As cores do próprio layout voltam. Você pode importar o tema de novo depois.",
    removeAction: "Remover tema",
    removedToast: "Tema removido.",
    exportedToast: "Tema exportado.",
    exportFailed: "Não foi possível exportar o tema.",
    previewFailed: "Não foi possível pré-visualizar o tema.",
    saveFailed: "Não foi possível salvar o tema neste dispositivo.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `O arquivo de tema tem mais de ${kb} KB.`,
      json: "O arquivo não é JSON válido.",
      shape: "O arquivo não é um tema do Yappers.",
      format: "Este formato de tema não é compatível.",
      name: "O nome do tema deve ter de 1 a 64 caracteres.",
      author: "O nome do autor deve ter de 1 a 64 caracteres.",
      base: "O layout indicado por este tema não está disponível.",
      scheme: "A escolha de claro ou escuro do tema é inválida.",
      look: "Esse layout não tem essa versão clara ou escura.",
      colours: "A lista de cores é inválida.",
      empty: "O tema não define nenhuma cor nem escolha de estrutura.",
      token: (token: string) => `Cor desconhecida: ${token}.`,
      value: (token: string) => `${token} não é um valor válido para o tipo.`,
      forbidden: (token: string) => `${token} usa um valor que o Yappers não permite.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground} sobre ${background} tem ${ratio}:1; é preciso pelo menos ${floor}:1.`,
      cycle: (token: string) => `${token} faz referência a si mesmo.`,
      structure: (key: string) => `Escolha de estrutura inválida: ${key}.`,
    },
  },
  densityComfortable: "Confortável",
  densityCompact: "Compacto",
} as const;
