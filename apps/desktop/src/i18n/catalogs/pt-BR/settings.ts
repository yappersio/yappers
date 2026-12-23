import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";

export const settingsMessages = {
  exportLogs: "Exportar logs",
  exportLogsDescription: "Logs recentes do app para solução de problemas.",
  exportLogsAction: "Salvar ZIP",
  logsExported: "Logs exportados.",
  blockedPeople: "Pessoas bloqueadas",
  tabGeneral: "Geral",
  tabPreviews: "Pré-visualizações",
  tabLockBackup: "Bloqueio e backup",
  tabLooks: "Visuais",
  tabSharing: "Compartilhamento",
  tabData: "Dados",
  tabAlerts: "Alertas",
  tabSounds: "Sons",
  tabServer: "Seu servidor",
  tabLicences: "Licenças",
  tabLimits: "Limites",
  pokes: {
    title: "Cutucadas",
    description: "Um pequeno cutucão entre amigos que estão online ao mesmo tempo.",
    toggle: "Receber cutucadas",
    toggleDescription:
      "Seus amigos poderão te cutucar enquanto vocês dois estiverem online. Desativado por padrão.",
    selfOffHint: "Ative para cutucar amigos que também ativaram.",
    failedTitle: "Não foi possível salvar.",
    failed: "A opção não mudou. Tente de novo.",
  },
  downloadsTitle: "Downloads",
  downloadsDm: "Mensagem direta",
  downloadsRefresh: "Atualizar",
  downloadsEmpty: "Nenhum arquivo neste dispositivo ainda.",
  downloadsPartial: "Não foi possível ler algumas conversas. Atualize para tentar de novo.",
  downloadsSentByYou: "Enviado por você",
  downloadsRemove: "Remover",
  downloadsRemoveTitle: "Remover deste dispositivo?",
  downloadsConfirm: "Outras pessoas não poderão mais baixar de você.",
  downloadsChanged: "Este arquivo ou sua sessão mudou. Atualize e tente de novo.",
  downloadsRemoved: "Arquivo removido deste dispositivo.",
  downloadsRemoveAll: "Remover todos",
  downloadsRemoveAllTitle: "Remover todos os arquivos deste dispositivo?",
  downloadsRemoveAllConfirm: "Os arquivos que você enviou ficam. Outras pessoas não poderão mais baixar o resto de você.",
  downloadsRemovedAll: (removed: number, kept: number): string => {
    const plural = new Intl.PluralRules("pt-BR");
    const removedText = plural.select(removed) === "one" ? `${removed} removido` : `${removed} removidos`;
    const keptText = plural.select(kept) === "one" ? `${kept} em uso fica` : `${kept} em uso ficam`;
    return kept > 0 ? `${removedText}, ${keptText}.` : `${removedText}.`;
  },
  cacheTitle: "Cache",
  cacheEmpty: "Nada para limpar.",
  cacheClear: "Limpar cache",
  cacheConfirmTitle: "Limpar o cache?",
  cacheConfirm: (size: string): string =>
    `Remove ${size} de arquivos de Space de outras pessoas deste dispositivo. Arquivos de mensagens diretas e seus próprios envios ficam.`,
  cacheCleared: (size: string, kept: number): string => {
    const plural = new Intl.PluralRules("pt-BR");
    return kept > 0
      ? `${size} liberados, ${plural.select(kept) === "one" ? `${kept} em uso fica` : `${kept} em uso ficam`}.`
      : `${size} liberados.`;
  },
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Mantidos: ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} retidos por outro dono` : "", reasons.mirrored > 0 ? `${reasons.mirrored} em um Space espelhado` : "", reasons.failed > 0 ? `${reasons.failed} não puderam ser removidos` : ""].filter((part) => part !== "").join(", ")}.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "Este arquivo está em uso agora. Tente de novo mais tarde."
      : code === "download_sent_by_you"
        ? "Arquivos enviados por você são mantidos neste dispositivo."
        : code === "download_changed"
          ? "Este arquivo ou sua sessão mudou. Atualize e tente de novo."
          : "Não foi possível concluir a operação do arquivo. Atualize e tente de novo.",
  accountBackupImport: "Importar backup",
  accountBackupImporting: "Importando…",
  accountBackupImportConfirmTitle: "Importar um arquivo de backup?",
  accountBackupImportConfirm:
    "Mescla amigos, Spaces, bloqueios e perfil. As configurações vêm do backup.",
  accountBackupImportConfirmLabel: "Escolher arquivo",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    const friends = plural.select(contacts) === "one" ? `${contacts} amigo restaurado` : `${contacts} amigos restaurados`;
    const waitingText = plural.select(waiting) === "one" ? `${waiting} amigo aguardando` : `${waiting} amigos aguardando`;
    const failedText = plural.select(failed) === "one" ? `${failed} não verificado` : `${failed} não verificados`;
    const spacesText = plural.select(spaces) === "one" ? `${spaces} Space` : `${spaces} Spaces`;
    const blocksText = plural.select(blocks) === "one" ? `${blocks} bloqueio` : `${blocks} bloqueios`;
    return `Backup importado: ${friends}, ${waitingText}, ${failedText}; ${spacesText}, ${blocksText}.`;
  },
  accountBackupImportLeft: "Alguns itens aparecem quando seus amigos ou dispositivos sincronizarem.",
  accountBackupImportOlder:
    "Esta cópia é mais antiga que seu backup mais novo, então suas configurações foram mantidas.",
  accountBackupSettingsSkipped: "Algumas configurações não foram aplicadas. Defina-as de novo em Configurações.",
  accountBackupImportRestart: "Reiniciar para aplicar",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Uma importação de backup está aguardando para terminar.",
  accountBackupFinishImport: "Concluir importação",
  accountBackupDiscardSkipped: "Um backup anterior e suas mensagens ainda estão pendentes. Conclua a importação para mantê-los ou descarte a cópia salva e importe o novo arquivo.",
  accountBackupReplaceSkipped: "Descartar e importar novo arquivo",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `O histórico de mensagens está incompleto. Foram verificados ${entries} registros, adicionados ${imported} e ignorados ${refused}. Você pode tentar importar de novo.`,
  accountBackupDiscardHistory: "Descartar cópia pendente",
  accountBackupDiscardHistoryWarning: "O backup salvo e as mensagens que ainda não foram importadas serão removidos. As mensagens já restauradas serão mantidas.",
  accountBackupFriendsToggle: "Fazer backup com amigos",
  accountBackupFriendsOffTitle: "Parar de fazer backup com amigos?",
  accountBackupFriendsOffDescription:
    "Ao desativar, você para de compartilhar backups neste dispositivo. Ao assinar uma revogação, o backup desse amigo e os registros de verificação são apagados deste dispositivo. Não é possível confirmar a entrega nem a exclusão das cópias remotas.",
  accountBackupWarnings: {
    importUnavailable: "Não foi possível ler a importação pendente. Você ainda pode alterar as configurações de backup.",
    more: "Mostrar mais amigos",
    unsigned: "Alguns pedidos de revogação ainda precisam da sua assinatura.",
    unconfirmed: "Pedidos assinados. A entrega e a exclusão das cópias remotas não foram confirmadas.",
    partial: "Backup parcial salvo. Faltam alguns registros. Guarde o backup anterior.",
    partialUnconfirmed: "Faltam alguns registros e não foi possível confirmar que o backup foi salvo. Guarde o backup anterior.",
  },
  accountBackupFriendsOffConfirm: "Desativar",
  accountBackupBuddiesTitle: "Amigos de confiança",
  accountBackupBuddiesDescription: "Amigos de confiança guardam os backups criptografados uns dos outros.",
  accountBackupHeldTotal: (friends: number, size: string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Você guarda backups de ${friends} ${plural.select(friends) === "one" ? "amigo" : "amigos"} (${size}).`;
  },
  accountBackupWaitingUnlock: "A chave da sua conta está bloqueada. Selecione “Fazer backup agora” e digite a senha do aplicativo se for solicitada.",
  accountBackupFinishPrompt: "Há um backup aguardando a conclusão da importação.",
  accountBackupNoFriends: "Adicione amigos para escolher amigos de confiança.",
  accountBackupBuddyVerified: (ago: string) => `Sua proteção foi verificada ${ago}`,
  accountBackupBuddyVerifiedNow: "Sua proteção foi verificada agora mesmo",
  accountBackupBuddyMutual: (name: string) => `${name} vai guardar seu backup; ainda não verificado`,
  accountBackupBuddyWaiting: (name: string) => `Aguardando ${name} confiar em você também`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} pediu para vocês serem amigos de confiança`,
  accountBackupBuddyHolding: (size: string) => `Você guarda o backup dessa pessoa (${size})`,
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Fazer backup agora",
  accountBackupBackingUp: "Fazendo backup…",
  accountBackupLast: (when: string) => `Último backup ${when}`,
  accountBackupNone: "Nenhum backup para seus amigos ainda.",
  accountBackupJustNow: "agora mesmo",
  accountBackupUnverified: "Nenhum amigo de confiança verificou seu backup em 14 dias.",
  accountBackupTitle: "Backup da conta",
  accountBackupWarning: "Não é uma garantia. Para segurança, exporte uma cópia ou pareie outro dispositivo.",
  accountBackupPassword: "Senha do app",
  accountBackupPasswordTitle: "Senha do app",
  accountBackupPasswordReason: "Para proteger o backup da sua conta.",
  accountBackupPasswordContinue: "Continuar",
  accountBackupRevealPassword: "Mostrar senha",
  accountBackupExport: "Exportar backup",
  accountBackupSaving: "Exportando…",
  accountBackupSaved: (destination: string) => `Backup da conta salvo em ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Backup salvo em ${destination}, mas não foi possível confirmar o salvamento.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "settings.accountBackupFailed"),

  routeTitle: "Configurações",
  autoDownloadTitle: "Downloads automáticos",
  autoDownloadPhotos: "Fotos",
  autoDownloadEveryone: "De todos",
  autoDownloadTrusted: "Amigos e meus Spaces",
  autoDownloadWifi: "Somente no Wi-Fi",
  autoDownloadNever: "Nunca",
  autoDownloadOtherFiles: "Vídeos e arquivos",
  autoDownloadOnTap: "Quando você tocar",
  mobileDataStorage: "Dados e armazenamento",
  changeSection: "Mudar seção de configurações",
  groupAccount: "Conta",
  groupExperience: "Experiência",
  groupNetwork: "Rede",
  groupSystem: "Sistema",
  sectionProfile: "Perfil",
  sectionAccounts: "Contas",
  sectionAppearance: "Aparência",
  sectionLanguage: "Idioma",
  sectionChat: "Conversa",
  sectionPrivacy: "Privacidade",
  sectionActivity: "Atividade",
  sectionContribution: "Compartilhamento",
  sectionStorage: "Armazenamento",
  sectionNetwork: "Relays",
  sectionDevices: "Dispositivos",
  sectionDiagnostics: "Diagnósticos",
  sectionAbout: "Sobre",
  sectionHelp: "Ajuda",
  sectionWorkspaces: "Canvas",
  sectionVoice: "Voz e áudio",
  sectionStickers: "Figurinhas",
  sectionBots: "Bots",
  chatTitle: "Conversa",
  languageSectionTitle: "Idioma",
  languagePickerLabel: "Idioma do app",
  languageSystem: (resolved: string): string => `Padrão do sistema: ${resolved}`,
  languageNames: {
    en: "Inglês",
    tr: "Turco",
    de: "Alemão",
    es: "Espanhol",
    fr: "Francês",
    "pt-BR": "Português (Brasil)",
  },
  languageNativeNames: {
    en: "English",
    tr: "Türkçe",
    de: "Deutsch",
    es: "Español",
    fr: "Français",
    "pt-BR": "Português (Brasil)",
  },
  profileTitle: "Perfil",

  profileAccountId: "ID da sua conta",
  profileAccountIdCopy: "Copiar ID da conta",
  profileAccountIdCopied: "ID da conta copiado",
  profileAccountIdCopyFailed: "Não foi possível copiar. Selecione o ID e copie.",
  profileBanner: "Banner",
  profileSaved: "Perfil salvo neste dispositivo.",
  profileSavedOffline: "Compartilhado quando você voltar a ficar on-line.",
  profileRefreshPending: "Seu perfil pode ter sido salvo. Mostrando a versão mais recente.",
  profileRefreshFailed: "Seu perfil pode ter sido salvo, mas não foi possível atualizá-lo.",
  profileStale: "O perfil mudou enquanto este rascunho estava aberto. Redefina o rascunho antes de salvar.",
  resetDraft: "Redefinir rascunho",
  /** The save bar of a section whose draft differs from what is saved. */
  unsavedChanges: "Mudanças não salvas",
  discardChanges: "Descartar",
  statusNotPresence: "Mostrado aos amigos, não é seu status on-line.",
  appearanceTitle: "Aparência",
  renderingTitle: "Renderização",
  material: "Material",
  materialGlass: "Vidro",
  materialTinted: "Colorido",
  materialSolid: "Sólido",

  motion: "Movimento",
  motionSystem: "Sistema",
  motionFull: "Completo",
  motionReduced: "Reduzido",
  portals: "Transições de portal",
  portalsFull: "Completo",
  portalsQuick: "Rápido",
  portalsOff: "Desativado",
  playPreview: "Reproduzir",
  portalPreviewLabel: "Prévia do portal",
  ambientEffects: "Efeitos ambiente",
  ambientOn: "Ativado",
  ambientLow: "Baixo",
  ambientOff: "Desativado",

  density: "Densidade",
  densityComfortable: "Confortável",
  densityCompact: "Compacto",
  appIconMatch: "Combinar ícone do app com o visual",
  appIconMatchDescription: "O ícone da tela inicial segue o visual ativo.",
  relayLabels: "Rótulos das abas",

  homePlace: "Lugar inicial",

  keepChanges: "Manter mudanças",
  cancelPreview: "Cancelar prévia",
  /** The bar that keeps a previewed look (THEME2). */
  previewBarLabel: "Prévia",
  previewNote: "Você está pré-visualizando mudanças. Mantenha-as, ou elas são desfeitas quando você sair.",
  resetAppearance: "Redefinir aparência",
  resetAppearanceConfirmTitle: "Redefinir aparência?",
  resetAppearanceConfirmBody:
    "Isto volta todas as configurações de aparência deste dispositivo ao padrão.",
  resetAppearanceConfirmAction: "Redefinir",
  appearanceSaveError: "Não foi possível salvar a aparência neste dispositivo.",
  privacyTitle: "Identidade e privacidade",
  receiptsTitle: "Confirmações",
  receiptsDescription: "Como seus contatos sabem o que você recebeu e leu.",
  readReceipts: "Confirmações de leitura",
  readReceiptsDescription:
    "Mostra quando você leu mensagens. Desativado, você não envia nem vê confirmações de leitura.",
  receiptsLoadFailed: "Não foi possível carregar esta configuração.",
  receiptsSaveFailed: "Essa alteração não foi salva. Tente de novo.",

  contributionTitle: "Compartilhamento de arquivos",
  contributionDescription: "Quanto dos arquivos dos outros este dispositivo guarda e compartilha.",
  contributionSaved: "Configurações de compartilhamento salvas.",
  contributionRefreshPending: "As configurações podem ter sido salvas. Mostrando os valores mais recentes.",
  voiceTitle: "Voz e áudio",

  voiceKeyboardTitle: "Teclado",
  aboutTitle: "Sobre e diagnósticos",
  quitTitle: "Sair",
  quitHint: "Ao fechar a janela, o Yappers continua aberto para mensagens e chamadas.",
  quitAction: "Sair do Yappers",
  windowsStartupTitle: "Inicialização",
  startWithWindows: "Iniciar com o Windows",
  windowsStartupFailed: "Não foi possível ler ou mudar a inicialização do Windows. Tente de novo.",
  schemaVersion: "Versão do formato dos dados",
  supportedSchemaVersion: "Formato mais novo compatível",
  storeOpen: "Dados locais abertos",
  contentDegraded: "O armazenamento de arquivos tem problemas",
  coarseNetwork: "Rede",
  fontsTitle: "Fontes",
  fontLicensesTrigger: "Licenças de fontes (OFL)",
  iconsTitle: "Ícones",
  /** `authors` is the artists' names joined into a list, `site` and `license` the library's. */
  iconsCredit: (authors: string, site: string, license: string) =>
    `Ícones por ${authors} de ${site} (${license})`,
  iconLicenseTrigger: "Licença dos ícones (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit:
    "Arte do Twemoji por Twitter e colaboradores, mantida por jdecked/twemoji, sob Creative Commons Attribution 4.0 (CC BY 4.0). Origem: github.com/jdecked/twemoji. Licença: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Dados de emoji por Emojibase (MIT), com anotações do Unicode CLDR sob a Unicode License v3. A arte e os dados são incluídos localmente.",
  emojiLicenseTrigger: "Origens e licenças dos emojis",
  noiseCreditTitle: "Supressão de ruído",
  noiseCredit:
    "A supressão de ruído por IA usa o RNNoise, de Jean-Marc Valin, Mozilla e Xiph.Org Foundation, por meio da biblioteca nnnoiseless de Joe Neeman (BSD-3-Clause).",
  noiseLicenseTrigger: "Licença do RNNoise",
  stickersCreditTitle: "Figurinhas",
  stickersCredit: (pack: string, author: string, license: string) => `${pack}: por ${author}, ${license}`,
  soundsCreditTitle: "Sons da interface",
  soundsCredit:
    "Os sons da interface são sintetizados com uma cópia adaptada do Cuelume, de Daniel Belyi, um conjunto selecionado de sons de interação em Web Audio (MIT).",
  soundsLicenseTrigger: "Licença dos sons (MIT)",
  yes: "Sim",
  no: "Não",
  sharingTitle: "Compartilhamento",
  usageTitle: "Uso",
  storageTitle: "Armazenamento",
  storageFile: "Arquivo de armazenamento",
  storageLastCleanup: "Última limpeza",
  storageResultNever: "Ainda não executada",
  storageResultStarted: "Interrompida na última vez",
  storageResultCompacted: (when: string): string => `Compactado ${when}`,
  storageResultTooLarge: "Grande demais para limpeza automática",
  storageResultNotWorth: "Nenhuma limpeza necessária",
  storageFreeUp: "Liberar espaço",
  storageFreeUpDetail: "Recupera espaço não usado quando o Yappers inicia.",
  storageCompactionQueued: "A limpeza roda na próxima vez que o Yappers iniciar.",
  storageRequested: "Solicitada",
  storageRestartNow: "Reiniciar agora",
  storageRestartFailed: "Não foi possível reiniciar o Yappers. Reinicie você mesmo.",
  oldDataTitle: "Dados antigos",
  oldDataDescription:
    "As pastas que o Yappers separou ficam até você excluí-las. Excluir uma destrói as chaves dela primeiro.",
  oldDataKept: (date: string): string => `Guardada à parte ${date}`,
  oldDataDatabase: "banco de dados",
  oldDataVault: "chaves",
  oldDataContains: (parts: readonly string[]): string => `Contém ${parts.join(" e ")}`,
  oldDataContainsNone: "Sem banco de dados ou chaves dentro",
  oldDataFound: "Dados antigos encontrados",
  oldDataRecovered: "Recuperado",
  oldDataRecover: "Recuperar",
  oldDataDelete: "Excluir",
  oldDataDeleteTitle: (name: string): string => `Excluir ${name}?`,
  oldDataDeleteDescription:
    "Isto exclui a pasta de dados antigos permanentemente. As chaves dela são destruídas primeiro, e não pode ser desfeito.",
  oldDataDeletePrompt: (name: string): string => `Digite ${name} para excluir.`,
  oldDataDeleteConfirm: "Excluir dados antigos",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("pt-BR", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Dados antigos excluídos.",
  oldDataReminder:
    "Seus dados antigos ainda estão guardados à parte. Exclua-os quando não precisar mais.",
  oldDataLoadFailed: "Não foi possível ler as pastas de dados antigos.",
  reshare: "Recompartilhando",
  pause: "Pausar",
  pauseDetail: "Para de servir cópias até você continuar, inclusive transferências em andamento",
  resources: "Recursos",
  cacheCustom: "Tamanho personalizado",
  cacheUnit: "Unidade de tamanho",
  cacheSize: "Tamanho do cache",
  /** `used` is the formatted size the copies take now. */
  cacheSizeDetail: (used: string): string =>
    `Arquivos de Space de outras pessoas que você abriu; os menos usados saem primeiro. Arquivos de conversas ficam separados. ${used} usados.`,
  cacheSizeNone: "Nenhum",
  cacheSizeUnlimited: "Ilimitado",
  contentLimit: "Limite de conteúdo",
  contentLimitDetail: "Quantas cópias guardar. 0: não guardar nenhuma.",
  concurrentTransfers: "Transferências simultâneas",
  concurrentTransfersDetail: "Cópias servidas de uma vez. 0: nunca servir cópias.",
  uploadRate: "Taxa de upload",
  uploadRateDetail: "Velocidade de upload para cópias. 0: nunca enviar cópias.",
  /** The native custody preview supplies the estimated release count and bytes. */
  releaseCopiesTitle: "Liberar algumas cópias?",
  contributionStale: "Estas configurações mudaram. Revise os valores atualizados e salve de novo.",
  releaseCopiesEstimate: (count: number, bytes: string) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `Cerca de ${count} ${plural.select(count) === "one" ? "cópia" : "cópias"} (${bytes}) ${plural.select(count) === "one" ? "será removida" : "serão removidas"}. Seus envios e arquivos de conversa recebidos ficam; baixar de novo exige alguém on-line.`;
  },
  releaseCopiesConfirm: "Salvar e liberar",
  releaseCopiesChanged: "Estas configurações mudaram enquanto você decidia.",
  conditions: "Condições",
  network: "Rede",
  battery: "Bateria",
  content: "Cópias",
  /** `used` and `limit` are formatted amounts of one kind (bytes or a count). */
  usageOfLimit: (used: string, limit: string): string => `${used} de ${limit}`,
  ownUsage: "Seus arquivos",
  /** `size` is a formatted byte size. */
  receivedUsage: "Recebidos em conversas",
  ownUsageValue: (size: string, count: number): string => {
    const plural = new Intl.PluralRules("pt-BR");
    return plural.select(count) === "one" ? `${size} em 1 arquivo` : `${size} em ${count} arquivos`;
  },
  networkRequireAllowed: "Somente em uma rede sem limite de dados",
  networkAllowUnknown: "Pausar em uma rede com limite de dados",
  networkAllowConstrained: "Também em uma rede com limite de dados",
  batteryRequireAllowed: "Somente na tomada",
  batteryAllowUnknown: "Pausar na bateria",
  batteryAllowConstrained: "Também na bateria",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Agora: sem limite de dados";
      case "constrained":
        return "Agora: com limite de dados";
      case "unknown":
        return "Agora: desconhecido neste dispositivo";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Agora: na tomada";
      case "constrained":
        return "Agora: na bateria";
      case "unknown":
        return "Agora: desconhecido neste dispositivo";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Ativado: cópias são servidas aos membros que pedem";
      case "disabled":
        return "Desativado: só seus próprios envios são servidos";
      case "paused":
        return "Pausado: só seus próprios envios são servidos";
      case "bandwidth_limit":
        return "Parado: a taxa de upload é 0";
      case "network_constrained":
        return "Aguardando: esta rede tem limite de dados";
      case "battery_constrained":
        return "Aguardando: este dispositivo está na bateria";
      case "serve_concurrency_limit":
        return "Parado: as transferências simultâneas são 0";
    }
  },
  storageScreenTitle: "Armazenamento",
  storageScreenDescription: "O que este dispositivo guarda e o que pode ser baixado de novo depois.",
  storageUsageTitle: "Uso",
  storageUsageDescription: (total: string): string => `${total} neste dispositivo.`,
  storageCacheDisabled: "Cache automático desativado",
  storageNoLimit: "Sem limite automático",
  storageOfLimit: (limit: string): string => `de ${limit} de limite automático`,
  storageByChat: "Uso por conversa",
  storagePartial: "Algumas conversas não puderam ser lidas; estes números são um mínimo.",
  storageKinds: {
    attachments: "Arquivos",
    stickers: "Figurinhas",
    avatars_covers: "Avatares e capas",
    yapp_state: "Estado de Yapp",
    caches: "Caches",
  },
  storageAllChats: "Todas as conversas",
  storageAllKinds: "Todos os tipos",
  storageFilterKind: "Tipo de arquivo",
  storageFilterChat: "Conversa",
  storageSort: "Ordenar",
  storageSortDate: "Mais recentes",
  storageSortSize: "Maiores",
  storageSortName: "Nome",
  storageSelectAll: "Selecionar todos os arquivos listados",
  storageSelectFile: (name: string): string => `Selecionar ${name}`,
  storageDelete: "Excluir cópias locais",
  storageDeleteSelected: (count: number): string => `Excluir ${count}`,
  storageDeleteTitle: "Excluir as cópias locais?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} arquivos (${size}) saem deste dispositivo. As conversas mantêm as mensagens e os arquivos podem ser baixados de novo.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} arquivos (${size}) incluem um envio seu ou um arquivo de mensagem direta que a outra pessoa ainda pode precisar. Estas últimas cópias não podem ser recuperadas deste dispositivo.`,
  storageDeleted: (count: number): string => `${count} arquivos locais excluídos.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `${removed} excluídos; ${failed} ficaram.`,
  storageChanged: "A lista de armazenamento mudou. Revise e tente de novo.",
  storageEmpty: "Nenhum arquivo corresponde a estes filtros.",
  storageOwnUpload: "Seu envio",
  storageLastCopy: "Última cópia",
  storageUnshared: "Não compartilhado",
  storageStopSharing: "Parar de compartilhar",
  storageResumeSharing: "Compartilhar de novo",
  storageFilesTitle: "Arquivos",
  storageFilesDescription: (count: number): string =>
    `${count} arquivos baixados que este dispositivo pode excluir ou parar de compartilhar.`,
  storageYappsTitle: "Yapps",
  storageYappsDescription:
    "Dados de Yapp que este dispositivo guarda. Apagar aqui nunca apaga a mensagem, e os outros membros mantêm as cópias deles.",
  storageYappsEmpty: "Nenhum Yapp guarda dados neste dispositivo.",
  storageYappWhere: {
    dm: (chat: string): string => `Mensagem direta com ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `Sala de app ${chat}`,
  },
  storageYappOpened: (date: string): string => `Aberto pela última vez em ${date}`,
  storageYappNeverOpened: "Não aberto neste dispositivo",
  storageYappSize: (size: string): string => `Cerca de ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `estado compartilhado ${state}, armazenamento local ${storage}, app ${app}`,
  storageYappHosted: "Você hospeda",
  storageYappKept: {
    dm: "O estado compartilhado faz parte do histórico da conversa. Para remover o Yapp e seus dados deste dispositivo, abra Informações do app e selecione “Remover desta conversa”.",
    channel: "Você hospeda este Yapp. Para parar de hospedá-lo e remover o estado compartilhado, apague a mensagem do Yapp no canal.",
    room: "A sala precisa desse estado compartilhado. Para que todos recomecem do zero, peça a quem administra a sala que substitua o aplicativo.",
  },
  storageYappDelete: "Apagar dados",
  storageYappDeleteLabel: (name: string): string => `Apagar os dados de ${name}`,
  storageYappDeleteTitle: (name: string): string => `Apagar os dados de ${name}?`,
  storageYappDeleteConfirm: (size: string): string =>
    `Cerca de ${size} saem deste dispositivo: o armazenamento local do Yapp e a cópia dele do estado compartilhado. A mensagem fica na conversa e os outros membros mantêm as cópias deles. Quando você abrir o Yapp de novo, o estado compartilhado volta deles.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `Cerca de ${size} do armazenamento local deste Yapp saem deste dispositivo. ${hosted ? "Como você hospeda este Yapp," : "Nesta conversa,"} o estado compartilhado fica aqui. A mensagem fica e os outros membros mantêm as cópias deles.`,
  storageYappDeleteAll: "Apagar todos os dados de Yapp",
  storageYappDeleteAllTitle: "Apagar todos os dados de Yapp deste dispositivo?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count === 1 ? "1 Yapp" : `${count} Yapps`}, cerca de ${size}. As mensagens e o estado compartilhado protegido ficam salvos. Os dados locais deste dispositivo são apagados permanentemente.`,
  storageYappDeleted: (size: string): string => `Dados de Yapp apagados, ${size} liberados.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `${cleared} apagados; ${failed} ficaram.`,
  storageYappAutoTitle: "Limpeza automática",
  storageYappAuto:
    "Os dados locais de um Yapp saem quando a mensagem dele é apagada. Depois de 30 dias sem abri-lo aqui, só o estado compartilhado que este dispositivo pode recuperar da conversa é limpo; o armazenamento próprio do Yapp fica até você apagá-lo. Os Yapps que você hospeda ficam.",
  storageYappAutoPending: "A primeira verificação acontece logo depois que o app abre.",
  storageYappAutoNone: (date: string): string => `Nada para limpar. Última verificação em ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `${size} liberados de ${count} Yapps desde que o app abriu. Última verificação em ${date}.`,
  storageLimitTitle: "Limite automático de cache",
  storageLimitDescription:
    "Ao atingir o limite, os arquivos mais antigos de outras pessoas saem primeiro. Seus envios e arquivos de MD ficam, e um arquivo aberto é baixado de novo.",
  storageLimit: "Limite de cache",
  storageLimitSaved: "Limite de armazenamento salvo.",
  storagePruneTitle: "Liberar espaço",
  storagePruneDescription: "Remover cópias locais antigas, as mais antigas primeiro. As últimas cópias ficam.",
  storagePrune: "Remover cópias antigas",
  storagePruneAges: {
    2592000000: {
      label: "Mais de 30 dias",
      confirm: "Remover cópias locais com mais de 30 dias na conversa e tipo escolhidos? As mensagens e arquivos das conversas ficam.",
    },
    7776000000: {
      label: "Mais de 90 dias",
      confirm: "Remover cópias locais com mais de 90 dias na conversa e tipo escolhidos? As mensagens e arquivos das conversas ficam.",
    },
    31536000000: {
      label: "Mais de um ano",
      confirm: "Remover cópias locais com mais de um ano na conversa e tipo escolhidos? As mensagens e arquivos das conversas ficam.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `${removed} arquivos (${size}) removidos${failed > 0 ? `; ${failed} ficaram` : ""}.`,
  storagePruneTarget: "Reduzir para",
  storagePruneToSize: "Reduzir",
  storagePruneTargetDescription: (size: string): string =>
    `Cópias que você pode remover na conversa e tipo escolhidos: ${size}. A redução remove as mais antigas primeiro até caber.`,
  storagePruneTargetConfirm: (size: string): string =>
    `Remover as cópias locais mais antigas na conversa e tipo escolhidos até restar no máximo ${size}? As últimas cópias e as mensagens e arquivos das conversas ficam.`,
  error: (code: string): string => commandErrorMessage("pt-BR", code, "settings.error"),
} as const;
