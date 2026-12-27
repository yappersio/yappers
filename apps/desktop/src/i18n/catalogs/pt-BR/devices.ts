import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";



export const deviceMessages = {
  thisDeviceRevokedShort: "Dispositivo revogado",
  thisDeviceRevoked: "Este dispositivo foi revogado",
  thisDeviceRevokedDetail: "Este dispositivo não consegue mais se conectar. Use suas palavras de recuperação ou outro dispositivo para voltar a entrar.",
  setUpAgain: "Configurar este dispositivo de novo",
  setUpAgainTitle: "Configurar este dispositivo de novo?",
  setUpAgainDetail:
    "Este dispositivo recomeça no pareamento ou na restauração com suas palavras. Os dados antigos ficam guardados à parte neste computador, não são excluídos.",
  setUpAgainConfirm: "Configurar de novo",
  title: "Dispositivos",
  backToSettings: "Voltar às Configurações",
  fieldTitle: "Mapa de dispositivos",
  archiveTitle: "Dispositivos removidos",
  connectedTitle: "Conexões",

  connectedRefresh: "Atualizar",
  connectedLoading: "Carregando conexões…",
  connectedUpdating: "Atualizando conexões…",
  connectedUnavailable: "Os detalhes de conexão ao vivo ainda não estão disponíveis.",
  connectedUnavailableHint: "Tente de novo quando a rede estiver pronta.",
  orbitFailed: "Não foi possível exibir o mapa de dispositivos.",
  connectedReadFailed: "Não foi possível atualizar as conexões",
  connectedRetryHint: "Tente de novo para ler as conexões atuais.",
  connectedEmpty: "Não está conectado a ninguém agora.",
  connectedPartial: "Algumas conexões podem estar faltando nesta leitura.",
  connectedCaptured: "Última leitura",
  connectedCount: (count: number, partial: boolean) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${partial ? "Pelo menos " : ""}${count} ${plural.select(count) === "one" ? "conectado" : "conectados"}`;
  },
  connectedServersTitle: "Servidores",
  connectedOtherTitle: "Outras conexões",
  connectedServerMailbox: "Caixa de correio",
  connectedServerPush: "Servidor de notificações",
  connectedServerMirror: (space: string) => `Espelho do Space: ${space}`,
  connectedServerMirrorGeneric: "Espelho do Space",
  connectedFriend: "Amigo",
  connectedMember: "Membro do Space",
  connectedBot: "Bot",
  connectedPairing: "Pareamento",
  connectedFriendRequest: "Pedido de amizade",
  connectedJoinRequest: "Pedido para entrar",
  connectedUnknown: "Conexão desconhecida",
  connectedDirectLan: "Direto · mesma rede",
  connectedDirectInternet: "Direto · internet",
  connectedRelayHost: (host: string) => `Relay · ${host}`,
  connectedSince: "Conectado desde",
  logDmReceived: "DM recebida",
  logDmSent: "DM enviada",
  logReadReceipt: "Confirmação de leitura",
  logSpaceMessage: (space: string | null) => space === null ? "Mensagem do Space" : `Mensagem do Space · ${space}`,
  logMailboxFetch: "Caixa de correio consultada",
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Direto" : path === "relayed" ? "Via relay" : "Caminho desconhecido",
  ledgerTitle: "Seus dispositivos",
  ledgerDescription: "Este dispositivo primeiro, depois seus outros dispositivos.",
  hideRemoved: "Ocultar dispositivos removidos",
  securityNotesTitle: "Notas de segurança",
  rootSeedNote:
    "Suas palavras de recuperação controlam sua conta. Elas nunca são enviadas para um dispositivo que você pareia.",
  pairingNote:
    "Adiciona um dispositivo à sua conta. Pode levar um momento para ele se atualizar.",
  revocationNote:
    "Revogar desconecta um dispositivo. Não é possível apagar o que ele já tem.",
  emptyTitle: "Este dispositivo não está listado",
  emptyDescription:
    "Ainda não está na sua lista de dispositivos. Tente de novo em um instante.",
  unavailableTitle: "Os dispositivos ainda não estão disponíveis",
  unavailableDescription:
    "Sua conta ainda não carregou a lista de dispositivos. Tente de novo.",
  onlyThisDeviceTitle: "Só este dispositivo por enquanto",
  onlyThisDeviceDescription:
    "Pareie outro dispositivo para usar o Yappers lá também.",
  activeCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "conectado" : "conectados"}`;
  },
  pendingCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "não pareado" : "não pareados"}`;
  },
  inactiveCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "inativo" : "inativos"}`;
  },
  conflictCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "precisa de atenção" : "precisam de atenção"}`;
  },
  revokedCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "removido" : "removidos"}`;
  },
  openDetails: (name: string) => `Abrir detalhes de ${name}`,
  inspectorTitle: "Detalhes do dispositivo",
  closeDetails: "Fechar detalhes do dispositivo",
  connectionOnline: "On-line",
  connectionChecking: "Verificando a conexão",
  connectionOffline: "Off-line",
  connectionUnknown: "Conexão desconhecida",
  statusLabel: "Status",
  nameLabel: "Nome",
  platformLabel: "Plataforma",
  addedLabel: "Adicionado",
  lastSeenLabel: "Visto pela última vez",
  rename: "Renomear",
  renameTitle: "Renomear este dispositivo",
  renameDescription: "O nome que seus outros dispositivos veem para este.",
  renameLabel: "Nome do dispositivo",
  renameReset: "Usar o nome do computador",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "ID do dispositivo",
  keyVersion: "Versão da chave",
  endpoint: "ID de rede",
  endpointNotProjected: "Não disponível",
  copyDeviceId: "Copiar ID do dispositivo",
  copyEndpointId: "Copiar ID de rede",
  copyManifestId: "Copiar ID da lista de dispositivos",
  deviceIdCopied: "ID do dispositivo copiado.",
  deviceIdCopyFailed: "Não foi possível copiar o ID do dispositivo.",
  endpointIdCopied: "ID de rede copiado.",
  endpointIdCopyFailed: "Não foi possível copiar o ID de rede.",
  manifestCopied: "ID da lista de dispositivos copiado.",
  manifestCopyFailed: "Não foi possível copiar o ID da lista de dispositivos.",
  technicalDetails: "Detalhes técnicos",
  manifestId: "ID da lista de dispositivos",
  revokeExplanation:
    "Desconecta este dispositivo. Ele não consegue ler novas mensagens nem agir por você.",
  revokeLocalNote:
    "Você está usando este dispositivo, então ele não pode ser revogado daqui.",
  revokedNote: "Este dispositivo foi desconectado da sua conta.",
  revokeNeedsAdminNote:
    "Para remover dispositivos, ative a administração neste dispositivo com suas palavras de recuperação.",
  revokeUnavailableNote: "Este dispositivo não pode ser revogado agora.",
  removedTitle: "Dispositivo não encontrado",
  removedDescription:
    "Este dispositivo não está mais na lista de dispositivos da sua conta.",
  detailHelp:
    "Mostra um dos seus dispositivos. Revogá-lo o desconecta da sua conta.",
  comparisonTitle: "Confira as palavras",
  comparisonApproverStep: "O novo dispositivo mostra quatro palavras. Continue só se forem iguais.",
  comparisonApproverAccount: "Adicionando a",
  comparisonNoName: "Nenhum nome definido",
  comparisonMatch: "Elas coincidem",
  comparisonMismatch: "Elas não coincidem",
  comparisonApproverConfirmed: "Aguardando o novo dispositivo…",
  comparisonWhy: "Por que palavras?",
  comparisonWhyBody:
    "Palavras iguais significam que seus dois dispositivos estão falando um com o outro, não com alguém que copiou seu código. Não há palavras no outro dispositivo? Escolha \"Elas não coincidem\".",
  pairingAuthorityExplanation:
    "O novo dispositivo recebe acesso total à sua conta.",
  pairingEnterCode: "Digitar um código",
  showCodeStep: "No seu novo dispositivo, escolha \"Parear com outro dispositivo\". Um celular escaneia este QR; um computador digita o código curto.",
  shortCodeLabel: "Código curto",
  longCodeToggle: "Mostrar o código longo",
  enterCodeInstead: "Digitar um código",
  showCodeInstead: "Mostrar um código",
  codeExpired: "Este código expirou.",
  newCode: "Novo código",
  keepCodePrivateBody:
    "Escaneie apenas com o seu próprio dispositivo. Não mostre em um compartilhamento de tela nem em uma foto.",
  reachingNewDevice: "Conectando…",
  comparisonApproverStepReverse:
    "Toque nas quatro palavras que o novo dispositivo mostra e escolha \"Elas coincidem\".",
  comparisonWhyBodyReverse:
    "Não há palavras no seu novo dispositivo? Alguém usou este código. Escolha \"Elas não coincidem\".",
  pairingApproved: "Dispositivo aprovado",
  pairingApprovedDetail: "O dispositivo foi adicionado. Pode levar um momento para ele se atualizar.",
  adminSeedExplanation:
    "Permite que este dispositivo gerencie seus dispositivos. As palavras são apagadas quando você enviar.",
  revokeDevice: "Revogar dispositivo",
  revokeConfirmTitle: (name: string) => `Revogar ${name}?`,
  revokeConfirmDescription:
    "Ele não consegue ler novas mensagens nem agir por você. Mantém o que já tem.",
  cleanupLabel: "Também excluir as mensagens recentes dele em todos os lugares",
  cleanupOff: "Desativado",
  cleanupWindow: (windowMs: number) =>
    windowMs === 3_600_000 ? "1 hora" : windowMs === 86_400_000 ? "24 horas" : "7 dias",
  cleanupCounting: "Contando...",
  cleanupCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    if (count === 0) return "Nada será excluído";
    return plural.select(count) === "one" ? `${count} mensagem será excluída` : `${count} mensagens serão excluídas`;
  },
  cleanupDone: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${count} mensagem excluída` : `${count} mensagens excluídas`;
  },
  revoked: "Dispositivo revogado",
  neverConnectedNote: "Este dispositivo nunca terminou o pareamento.",
  removeDevice: "Remover",
  removeConfirmTitle: (name: string) => `Remover ${name}?`,
  removeConfirmDescription: "Ele nunca terminou o pareamento. Será removido da sua conta.",
  removeDone: "Dispositivo removido",
  revokeCommittedDegraded:
    "O dispositivo foi revogado, mas algumas telas podem levar um momento para atualizar.",
  pairDevice: "Parear dispositivo",
  localDevice: "Este dispositivo",
  otherDevice: (index: number | null) =>
    index === null ? "Outro dispositivo" : `Outro dispositivo ${index}`,
  enableAdmin: "Ativar administração",
  enableAdminSubtitle: "Digite as palavras de recuperação da sua conta",
  seedWords: "Palavras de recuperação",
  seedWordN: (index: number) => `Palavra de recuperação ${index}`,
  showSeedWords: "Mostrar palavras",
  pairNewDevice: "Parear novo dispositivo",

  pairingCode: "Código de pareamento",
  pairingCodeHint: "O código curto do novo dispositivo (XXXXX-XXXXX) ou o código longo.",
  pairingConnecting: "Conectando…",
  pairingCodeInvalid: "Esse não é um código de pareamento. Copie o código inteiro do novo dispositivo.",
  pair: "Parear",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Conectado";
      case "revoked":
        return "Removido";
      case "conflict":
        return "Precisa de atenção";
      case "pending":
        return "Não pareado";
      case "inactive":
        return "Inativo";
    }
  },
  removal: (removal: NonNullable<DeviceSnapshot["removal"]>): string => {
    switch (removal) {
      case "removing":
        return "Removendo…";
      case "publishing":
        return "Concluindo a remoção…";
      case "failed":
        return "A remoção não terminou";
    }
  },
  retryRemoval: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? "Tentar remover de novo" : `Tentar remover os ${count} de novo`;
  },
  removalTitle: "Remoções de dispositivos",
  // #32/#34: the restore step (the backup search, then the devices you no longer use) and the
  // unused-device strip.
  restore: {
    fetchUnlock: "Desbloqueie sua conta para solicitar uma cópia do seu backup.",
    unlockToFetch: "Desbloquear e pedir",
    askPending: "Sua solicitação anterior ainda está em andamento. Tente novamente em instantes.",
    title: "Restaurando sua conta",
    connectingDevice: (name: string) => `Conectando ao seu dispositivo ${name}…`,
    searching: "Encontrando seu backup",
    searchingDetail:
      "Amigos de confiança guardam uma cópia criptografada. Isso pode levar alguns minutos.",
    found: "Backup encontrado. Restaurando…",
    needsUnlock: "Seu backup foi encontrado. Desbloqueie para restaurá-lo.",
    restore: "Restaurar",
    installed: "Amigos e Spaces restaurados",
    installedDetail: (contacts: number, spaces: number, waiting: number, failed: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      const contactsText = plural.select(contacts) === "one" ? `${contacts} amigo restaurado` : `${contacts} amigos restaurados`;
      const waitingText = plural.select(waiting) === "one" ? `${waiting} amigo aguardando` : `${waiting} amigos aguardando`;
      const failedText = plural.select(failed) === "one" ? `${failed} não verificado` : `${failed} não verificados`;
      const spacesText = plural.select(spaces) === "one" ? `${spaces} Space restaurado` : `${spaces} Spaces restaurados`;
      return `${contactsText}, ${waitingText}, ${failedText}; ${spacesText}.`;
    },
    continueWithoutBackup: "Pular backup",
    skipTitle: "Começar sem seu backup?",
    skipDescription: "Seus amigos mantêm seu backup antigo por enquanto. Quando você fizer backup de novo, ele substitui o deles.",
    continue: "Continuar",
    reviewTitle: "Remover dispositivos não usados",
    reviewLead: "Até você removê-los, estes dispositivos ainda podem ler suas novas mensagens.",
    lastSeen: (ago: string) => `Visto pela última vez ${ago}`,
    notSeen: "Não visto desde a restauração",
    removeSelected: (count: number) => `Remover selecionados (${count})`,
    keepAll: "Manter todos",
    reviewDone: "Concluir",
    removeTitle: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Remover 1 dispositivo?" : `Remover ${count} dispositivos?`;
    },
    removeDescription: "Eles param de receber suas mensagens. Um dispositivo que você ainda tem pode ser pareado de novo.",
    removed: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? `${count} dispositivo removido` : `${count} dispositivos removidos`;
    },
    removeIncomplete: "Alguns dispositivos não foram removidos. Tente de novo em Dispositivos.",
    removeSkipped: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one"
        ? "1 dispositivo selecionado não foi removido porque não é mais elegível."
        : `${count} dispositivos selecionados não foram removidos porque não são mais elegíveis.`;
    },
    confirmTitle: "Seu backup foi encontrado",
    settingsOverwrite: "Concluir a restauração pode substituir as configurações deste dispositivo pelas do backup.",
    targetChanged: "Este backup não está mais disponível para restauração.",
    searchFailed: "Não foi possível concluir a busca pelo backup.",
    confirmBody: (holder: string | null) =>
      `${holder ?? "Um amigo de confiança"} guarda uma cópia do seu backup. Restaurar?`,
    confirmMade: "Feito",
    confirmFound: "Encontrado",
    confirmHolds: "Contém",
    holds: (contacts: number, spaces: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${contacts} ${plural.select(contacts) === "one" ? "amigo" : "amigos"}, ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}`;
    },
    notNow: "Agora não",
    // RT-12: a found copy older than a backup the restore learned of.
    olderCopy: (newer: string) =>
      `Existe um backup mais recente desta conta (versão ${newer}). Esta cópia é mais antiga: instalá-la traz de volta um estado anterior.`,
    // RT-2: the holders that answered the restore as friends, before any friend request.
    answered: {
      title: "Estas pessoas responderam como seus amigos",
      lead: "Marque quem você quer de volta como amigo. Só eles recebem uma solicitação de amizade; os demais, nada.",
      send: "Enviar solicitações de amizade",
    },
    unused: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one"
        ? "1 dispositivo não é visto há um tempo e ainda pode ler novas mensagens."
        : `${count} dispositivos não são vistos há um tempo e ainda podem ler novas mensagens.`;
    },
    unusedWhere: "Remova-o em um dispositivo com suas palavras de recuperação.",
    review: "Revisar",
    stillUse: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Eu ainda uso" : "Eu ainda uso todos";
    },
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
    askFriend: "Pedir a um amigo",
    ask: {
      title: "Restaurar de um amigo",
      lead: "Peça a um amigo de confiança que guarda seu backup: digite o código de amigo dessa pessoa ou escolha-a.",
      codeLabel: "Código de amigo",
      friendsLabel: "Seus amigos",
      send: "Pedir",
      connecting: (name: string | null) => (name === null ? "Conectando ao seu amigo…" : `Conectando a ${name}…`),
      found: (name: string | null) => (name === null ? "Seu backup foi encontrado" : `${name} tem seu backup`),
      restoring: "Restaurando seus amigos e Spaces…",
      back: (contacts: number, spaces: number) => {
        const plural = new Intl.PluralRules("pt-BR");
        return `${contacts} ${plural.select(contacts) === "one" ? "amigo" : "amigos"}, ${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"} de volta.`;
      },
      reason: {
        incomplete: "Ainda não foi possível restaurar alguns registros. Guardamos a cópia criptografada. Tente de novo depois que seus dispositivos sincronizarem.",
        no_copy: "Este amigo não guarda seu backup. Tente outro amigo.",
        unreachable: "Não foi possível alcançar este amigo. Peça para ele abrir o Yappers e tente de novo.",
        invalid_code: "Esse código não funcionou. Confira-o ou tente outro amigo.",
        needs_unlock: "Seu backup foi encontrado. Desbloqueie para restaurá-lo.",
      } as Record<string, string>,
      settingsEntry: "Recuperar meu backup",
      // Owner request 2026-11-06: a friend's copy on a working device adds only what is missing.
      merge: {
        title: "Adicionar o que está faltando?",
        description: "Só o que falta neste dispositivo vem do backup, e nada aqui é removido. Amigos que você removeu e Spaces que você deixou desde então continuam assim.",
        confirm: "Adicionar o que falta",
        keptBy: "Guardado por",
        friends: "Amigos",
        spaces: "Spaces",
        settings: "Configurações",
        nothingTitle: "Nada novo neste backup",
        nothingDetail: "Este dispositivo já tem tudo o que há nele.",
        added: (friends: number, spaces: number, settings: number) => {
          const plural = new Intl.PluralRules("pt-BR");
          const parts = [
            friends > 0 ? `${friends} ${plural.select(friends) === "one" ? "amigo" : "amigos"}` : null,
            spaces > 0 ? `${spaces} ${plural.select(spaces) === "one" ? "Space" : "Spaces"}` : null,
            settings > 0 ? `${settings} ${plural.select(settings) === "one" ? "configuração" : "configurações"}` : null,
          ].filter((part) => part !== null);
          return parts.length === 0 ? "Backup mesclado" : `Adicionado: ${parts.join(", ")}`;
        },
      },
      summary: {
        searching: "Ainda procurando com seus amigos",
        restoring: "Restaurando…",
        waiting: "Encontrado, aguardando você",
        restored: "Restaurado",
        not_found: "Ainda não encontrado",
      },
    },
  },
  orbitLabel: "Órbita de conexões: este dispositivo no centro, cada conexão em sua própria órbita",
  orbitRelayVia: (host: string) => `Relay · ${host}`,
  orbitDirect: "Direta",
  orbitOffline: "Offline",
  orbitRtt: (ms: number) => `${ms < 1 ? "<1" : ms} ms`,
  orbitGate: (host: string) => `Servidor relay · ${host}`,
  networkThisDevice: "Este dispositivo",
  networkDevice: "Dispositivo",
  networkHomeRelay: "Relay principal",
  networkPrivacy: "Modo privado",
  networkPrivacyState: (on: boolean) => on ? "Ativado" : "Desativado",
  networkLinks: "Conexões",
  networkLinksValue: (direct: number, relayed: number) => `${direct} diretas · ${relayed} via relay`,
  activityTitle: "Atividade",
  mapInfoLabel: "Sobre o mapa de dispositivos",
  hudYou: "Você",
  hudAbstract: "Lugares abstratos · sem IP",
  legendDirect: "Direta",
  legendRelay: "Via relay",
  logTyping: "digitando",
  error: (code: string): string => commandErrorMessage("pt-BR", code, "devices.error"),
} as const;
