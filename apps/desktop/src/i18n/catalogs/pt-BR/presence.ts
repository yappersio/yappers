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
    one: " está digitando…",
    comma: ", ",
    and: " e ",
    two: " estão digitando…",
    several: "Várias pessoas estão digitando…",
  },
  activity: {
    playing: (name: string) => `Jogando ${name}`,
    listening: (name: string) => `Ouvindo ${name}`,
    using: (name: string) => `Em ${name}`,
  },
  activitySettings: {
    title: "Status de atividade",
    description: "Somente este dispositivo. Desativado por padrão.",
    master: "Compartilhar o que estou fazendo",
    masterDescription:
      "Compara jogos e aplicativos em execução com uma pequena lista integrada a cada poucos segundos.",
    privacy:
      "Somente o nome do aplicativo correspondente, o tipo e quando começou saem deste dispositivo. Sua lista de processos nunca sai.",
    shareWith: "Compartilhar com",
    everyone: "Todos com quem compartilho presença",
    friends: "Somente amigos",
    friendsDescription:
      "Somente Spaces cujos outros membros atuais são todos amigos aceitos.",
    spaces: "Spaces escolhidos",
    chooseSpaces: "Escolher Spaces",
    music: "Mostrar música",
    musicDescription:
      "Lê a sessão de mídia do sistema. O macOS não tem API pública de Reproduzindo agora, então a música não é detectada lá.",
    hidden: "Aplicativos ocultos",
    hiddenDescription: "Um aplicativo oculto nunca é compartilhado, mesmo enquanto está aberto.",
    noHidden: "Nada está oculto.",
    custom: "Seus aplicativos",
    customDescription:
      "Adicione um aplicativo que o catálogo não conhece pelo executável ou nome do aplicativo.",
    customExecutable: "Executável ou nome do aplicativo",
    customName: "Nome exibido",
    customKind: "Tipo",
    customPlaying: "Jogo",
    customUsing: "Aplicativo",
    addApp: "Adicionar aplicativo",
    removeApp: (name: string) => `Remover ${name}`,
    preview: "Prévia ao vivo",
    previewDescription: "O que as outras pessoas veem agora.",
    previewNothing: "Nada agora.",
    previewOff: "O compartilhamento de atividade está desativado.",
    checkNow: "Verificar agora",
    lastChecked: (time: string) => `Verificado ${time}`,
    mobileUnavailable:
      "A detecção roda no desktop. Celulares podem mostrar o que os outros compartilham e definir um status manual no perfil.",
    invalidExecutable: "Informe o executável ou nome do aplicativo.",
    invalidName: "Informe um nome exibido.",
    invalidTooLong: "Essa entrada é longa demais.",
    tooManyApps: "Remova um aplicativo antes de adicionar outro.",
    loadFailedTitle: "Não foi possível carregar estes ajustes",
    loadFailed: "Os ajustes de atividade deste dispositivo não puderam ser lidos.",
    saveFailedTitle: "Essa alteração não foi salva",
    saveFailed: "O compartilhamento de atividade pode estar desativado ou inalterado.",
  },
  settings: {
    groupTitle: "Presença e digitação",
    groupDescription: "Somente este dispositivo.",
    shareStatus: "Mostrar quando eu estiver on-line",
    shareStatusDescription:
      "Membros do Space veem quando você está on-line e quando foi visto pela última vez.",
    typingIndicators: "Indicadores de digitação",
    typingIndicatorsDescription:
      "Veja quando os outros digitam e deixe que vejam você.",
    hiddenNote:
      "Pessoas conectadas diretamente ainda podem perceber que você está on-line.",
    loadFailedTitle: "Não foi possível carregar estas configurações",
    loadFailed: "Não foi possível ler as configurações de presença deste dispositivo.",
    saveFailedTitle: "Essa mudança não foi salva",
    saveFailedApplied: "Ela vale até o Yappers reiniciar.",
    saveFailedUnchanged: "Nada foi alterado.",
    saveFailedUnknown: "Estes controles podem estar desatualizados. Abra esta página de novo.",
  },
} as const;
