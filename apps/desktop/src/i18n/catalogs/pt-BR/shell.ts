import { commandErrorMessage } from "../../commandErrors";
// Catalog of the shell core (design-system 9): title strip, window controls
// and menu, system navigation, switcher, identity strip, status pill and
// shortcuts. Owned by P2A.

export const shellMessages = {
  /** Route names: the system navigation, the nav column's name and a portal's origin label. */
  routes: {
    workspaces: "Canvas",
    home: "Início",
    people: "Pessoas",
    messages: "Mensagens",
    spaces: "Spaces",
    devices: "Dispositivos",
    activity: "Atividade",
    settings: "Configurações",
  },
  regions: {
    banner: "Yappers",
    sysnav: "Yappers",
    switcher: "Spaces",
  },
  sysnav: {
    more: "Mais",
    peopleAttention: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `Pessoas, ${count} ${plural.select(count) === "one" ? "solicitação pendente" : "solicitações pendentes"}`;
    },
    messagesUnread: (count: number) => `Mensagens, ${count} não lidas`,
    settings: "Configurações",
  },
  search: {
    label: "Buscar",
  },
  status: {
    online: "On-line",
    starting: "Iniciando\u2026",
    waiting: "Sem conta",
    offline: "Off-line",
    networkError: "Erro de rede",
    notConfigured: "Não configurado",
    refreshing: "Atualizando",
    storageLimited: "Armazenamento limitado",
    storageLimitedDetail:
      "O armazenamento precisa de atenção; o que está aqui continua legível.",
    refreshFailed: "Não foi possível atualizar o status.",
    openActivity: (state: string) => `${state}. Abrir atividade de rede`,
    node: (id: string) => `Nó ${id}`,
    jumping: (from: string, to: string) => `Saltando ${from} -> ${to}`,
    jumpingSpoken: (from: string, to: string) => `Saltando de ${from} para ${to}`,
    paths: (direct: number, relayed: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${direct} ${plural.select(direct) === "one" ? "direto" : "diretos"} \u00b7 ${relayed} via relay`;
    },
  },
  window: {
    menu: "Janela",
    minimize: "Minimizar",
    maximize: "Maximizar",
    restore: "Restaurar",
    close: "Fechar",
  },
  drawer: {
    open: "Abrir navegação",
    close: "Fechar navegação",
  },
  switcher: {
    error: "Não foi possível carregar os Spaces.",
    retry: "Tentar de novo",
    create: "Novo Space",
    join: "Entrar com um código ou link",
    addSpace: "Adicionar um Space",
    addSpaceCreateDescription: "Crie seu próprio Space",
    addSpaceJoin: "Entrar em um Space",
    addSpaceJoinDescription: "Link ou código de convite",
    unread: (count: number) => `${count} não lidas`,
    voiceLive: "voz conectada",
    refreshing: "atualizando",
    owner: "proprietário",
    syncingSpace: "Sincronizando Space",
    syncing: {
      connecting: "sincronizando",
      noPeerReachable: "aguardando um membro on-line",
      unreachable: "não foi possível sincronizar",
    },
    spaceItem: (name: string, facts: readonly string[]) =>
      facts.length === 0 ? name : `${name}, ${facts.join(", ")}`,
    groupItem: (name: string, count: number) => `${name}, grupo de ${count}`,
    itemMenu: (name: string) => `Ações de ${name}`,
    pin: "Fixar",
    unpin: "Desafixar",
    moveEarlier: "Mover para antes",
    moveLater: "Mover para depois",
    moveToGroup: "Mover para grupo",
    newGroup: "Novo grupo",
    removeFromGroup: "Remover do grupo",
    renameGroup: "Renomear grupo",
    leaveSpace: "Sair do Space",
    leaveFailed: (_code: string) => commandErrorMessage("pt-BR", _code, "shell.leaveFailed"),
    layoutFailed: "Não foi possível salvar a ordem do seletor neste dispositivo.",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
    unread: (count: number) => `${count} não lidas`,
    voiceHere: "Você está na voz aqui",
    owner: "Este Space é seu",
  },
  spaceHeader: {
    members: (count: number, formatted: string) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${formatted} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    online: (formatted: string) => `${formatted} on-line`,
    syncing: {
      connecting: "Sincronizando",
      noPeerReachable: "Aguardando um membro on-line",
      unreachable: "Não foi possível sincronizar",
    },
    retry: "Tentar de novo",
  },
  /** 0.0.1 test #75: a Space this device is still fetching -- its status dialog, menu and actions. */
  syncingSpace: {
    state: {
      connecting: "Sincronizando…",
      noPeerReachable: "Aguardando um membro on-line",
      unreachable: "Não foi possível sincronizar",
    },
    step: {
      connecting: "Obtendo este Space de um membro.",
      noPeerReachable: "Aguardando um membro on-line",
      unreachable: "Não foi possível sincronizar",
    },
    lastTried: (ago: string) => `Tentado pela última vez ${ago}`,
    lastTriedNow: "Tentado pela última vez agora mesmo",
    notTried: "Ainda não tentado",
    members: (count: number, formatted: string) => {
      const plural = new Intl.PluralRules("pt-BR");
      return count === 0
        ? "Nenhum membro conhecido ainda"
        : `${formatted} ${plural.select(count) === "one" ? "membro pode compartilhar" : "membros podem compartilhar"}`;
    },
    status: "Status de sincronização",
    retry: "Tentar de novo",
    retrying: "Tentando de novo",
    retryFailed: (code: string) => commandErrorMessage("pt-BR", code),
    leaveTitle: (name: string) => `Sair de ${name}?`,
    leaveDetail: "Ele sai dos seus Spaces em todos os seus dispositivos. Um convite traz você de volta.",
    left: "Space abandonado",
    leaveFailed: (code: string) => commandErrorMessage("pt-BR", code, "shell.leaveFailed"),
  },
  /** The link maps of Open Sky, Aperture and the default: how each node is reached, for the list read aloud. */
  linkMap: {
    pathDirect: "direto",
    pathRelayed: "via relay",
    pathConnecting: "conectando",
    pathOnline: "on-line, sem conexão ativa",
    yourDevice: "seu dispositivo",
  },
  identity: {
    label: "Sua conta",
    thisDevice: "Este dispositivo",
    noProfile: "Configure seu perfil",
    online: "On-line",
    offline: "Off-line",
    appearOffline: "Aparecer off-line",
    deviceOnly: "Somente este dispositivo",
    statusUnknown: "Status indisponível",
    changeStatus: (status: string) => `${status}. Mudar status`,
    retryStatus: "Tentar atualizar o status",
    mute: "Silenciar",
    deafen: "Ensurdecer",
    settings: "Configurações",
    loadingFriendCode: "Carregando código de amigo\u2026",
    gettingFriendCode: "Obtendo código de amigo\u2026",
    getFriendCode: "Obter um código de amigo",
    retryFriendCode: "Tentar de novo o código de amigo",
    copyFriendCode: (code: string) => `Copiar código de amigo ${code}`,
    copyingFriendCode: "Copiando código de amigo\u2026",
    friendCodeHidden: "Código de amigo oculto durante o compartilhamento",
    friendCodeCopied: "Código de amigo copiado",
    friendCodeCopyFailed: "Não foi possível copiar o código de amigo.",
    friendCodeGetFailed: "Não foi possível criar o código de amigo. Tente de novo.",
  },
  voiceChip: {
    open: (place: string) => `Voz: ${place}. Abrir o painel de voz`,
    mute: "Silenciar",
    unmute: "Ativar microfone",
    leave: "Desconectar",
  },
  context: {
    show: "Mostrar detalhes",
    hide: "Ocultar detalhes",
    resize: "Redimensionar detalhes",
    close: "Fechar detalhes",
    fallback: "Detalhes",
  },
  shortcuts: {
    title: "Atalhos de teclado",
    description: "As mesmas teclas funcionam em todas as experiências.",
    groups: {
      navigation: "Navegação",
      messages: "Mensagens",
      voice: "Voz",
      general: "Geral",
    },
    items: {
      palette: "Abrir a paleta de comandos",
      search: "Buscar no lugar atual",
      previousSpace: "Space anterior",
      nextSpace: "Próximo Space",
      spaceByNumber: "Space de 1 a 9 na ordem do seletor",
      previousChannel: "Canal anterior",
      nextChannel: "Próximo canal",
      previousUnread: "Canal anterior com mensagens não lidas",
      nextUnread: "Próximo canal com mensagens não lidas",
      nextRegion: "Próxima região",
      previousRegion: "Região anterior",
      newestToast: "Notificação mais recente",
      settings: "Configurações",
      lock: "Bloquear o Yappers",
      shortcuts: "Atalhos de teclado",
      windowMenu: "Menu da janela",
      contextMenu: "Menu do item em foco",
      closeLayer: "Fechar, cancelar ou limpar",
      editLast: "Editar sua última mensagem, com o compositor vazio",
      sharedContent: "Mídia, arquivos e links compartilhados desta conversa",
      mute: "Silenciar",
      deafen: "Ensurdecer",
      pushToTalk: "Falar enquanto segura",
    },
    range: (from: string, to: string) => `${from} até ${to}`,
  },
  keys: {
    ctrl: "Ctrl",
    alt: "Alt",
    shift: "Shift",
    names: {
      ArrowUp: "Cima",
      ArrowDown: "Baixo",
      ArrowLeft: "Esquerda",
      ArrowRight: "Direita",
      Escape: "Esc",
      " ": "Espaço",
      k: "K",
      f: "F",
      l: "L",
      m: "M",
      d: "D",
      "`": "Crase",
    },
  },
  notFound: {
    title: "Destino indisponível",
    detail:
      "Ele pode ter sido removido ou não é compatível aqui.",
    home: "Voltar ao Início",
  },
  routeError: {
    title: "Não foi possível abrir esta tela",
    detail: "Algo deu errado. Seus dados não mudaram.",
    reload: "Recarregar esta tela",
  },
} as const;
