import { commandErrorMessage } from "../../commandErrors";
// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  showWords: "Mostrar palavras de recuperação",
  showWordsWarning: "Qualquer pessoa que veja estas palavras pode tomar sua conta. Verifique se ninguém está olhando e não tire print.",
  showWordsDone: "Concluir",
  showWordsWrongPassword: "Senha incorreta. Tente de novo.",
  showWordsWait: "Aguarde um momento antes de tentar a senha de novo.",
  showWordsUnavailable: "As palavras de recuperação ficam nos seus dispositivos administradores.",
  showWordsFailed: "Não foi possível mostrar as palavras de recuperação. Tente de novo.",
  startupSchemaTitle: "Versão de dados não compatível",
  startupStoreTitle: "Não foi possível ler os dados locais",
  startupBackendTitle: "O Yappers não está respondendo",
  // A start whose local data did not open (R-DESK-3): a title and a line per failure code.
  startupIoTitle: "Não é possível acessar a pasta de dados",
  startupIoDetail:
    "Verifique se nenhum programa, como antivírus, bloqueia a pasta.",
  startupBusyTitle: "Outro programa está usando seus dados",
  startupBusyDetail:
    "Feche o programa que está com a pasta de dados do Yappers aberta e tente de novo. Nada foi alterado.",
  startupDiskFullTitle: "O disco está cheio",
  startupDiskFullDetail: "Libere espaço e tente de novo. Nada foi alterado.",
  startupCorruptTitle: "Seus dados locais estão danificados",
  startupCorruptDetail: "Tente de novo. Se continuar falhando, recupere seus dados.",
  startupPairingTitle: "Não foi possível retomar o pareamento",
  startupPairingDetail:
    "Não foi possível ler um pareamento de dispositivo inacabado. Tente de novo ou salve os logs.",
  startupOpenTitle: "Não foi possível abrir seus dados",
  startupOpenDetail: "Tente de novo. Se continuar falhando, recupere seus dados.",
  startupKeystoreTitle: "Desbloqueie seu chaveiro",
  startupKeystoreDetail:
    "O Yappers não consegue ler a chave do seu dispositivo porque o chaveiro do sistema recusou ou não está disponível. Desbloqueie-o (ou conclua a configuração do keystore do Android) e tente de novo.",
  startupKeystorePersistentTitle: "Seu chaveiro continua recusando",
  startupKeystorePersistentDetail:
    "O chaveiro recusou várias vezes, então o Yappers não consegue ler a chave do seu dispositivo. Desbloqueie-o e tente de novo. Começar do zero mantém seus dados antigos à parte.",
  startupNewerAppTitle: "Atualize o Yappers primeiro",
  startupNewerAppDetail: "Uma versão mais nova do Yappers gravou estes dados. Atualize o app para abri-los.",
  startupWipeTitle: "Conclua a limpeza primeiro",
  startupWipeDetail: "Nada abre até a limpeza inacabada terminar. Tente de novo para continuar.",
  startupFreshUnavailableTitle: "Começar do zero não está disponível",
  startupFreshUnavailableDetail:
    "Esta falha não pode ser movida à parte nesta tela. Tente de novo ou atualize o Yappers.",
  startupFreshFailedTitle: "Seus dados não foram movidos",
  startupFreshFailedDetail:
    "Não foi possível mover a pasta de dados à parte, então nada mudou. Feche outros apps que a usam e tente de novo.",
  recoverData: "Recuperar dados",
  recoverDataDetail:
    "Vamos separar os dados danificados, começar do zero e trazer de volta o que puder ser lido. Nada é excluído.",
  recoverNewerConfirmTitle: "Recuperar dados de uma versão mais nova?",
  recoverNewerConfirmDetail:
    "Estes dados foram gravados por uma versão mais nova do Yappers. Recuperar os move à parte; nada é excluído. Esta versão traz de volta apenas o que consegue ler. Atualizar o app é a melhor escolha.",
  recoverNewerConfirm: "Mover à parte e recuperar",
  recoverDataFailed: (code: string): string =>
    commandErrorMessage("pt-BR", code, "recovery.recoverDataFailed"),
  exportData: "Exportar meus dados",
  exportDataHint: "Seu disco pode estar falhando. Copie seus dados para outra unidade ou um pendrive primeiro e tente de novo.",
  exportDataDone: (destination: string) => `Copiado para ${destination}.`,
  exportDataPartial: (destination: string, failed: number) => `Copiado para ${destination}. ${failed} arquivos não puderam ser lidos e ficaram de fora.`,
  exportDataFailed: (code: string): string =>
    commandErrorMessage("pt-BR", code, "recovery.exportDataFailed"),
  freshStart: "Começar do zero",
  freshStartTitle: "Mover seus dados à parte?",
  freshStartDetail:
    "Seus dados antigos ficam guardados à parte e o Yappers reinicia vazio.",
  freshStartConfirm: "Mover e reiniciar",
  freshStartWarningContinue: "Continuar",
  freshStartNewerWarningTitle: "Começar do zero mesmo assim?",
  freshStartNewerWarningDetail:
    "Atualize o Yappers primeiro se puder. Começar do zero move estes dados à parte; nada é excluído.",
  freshStartKeystoreWarningTitle: "Começar do zero sem seu chaveiro?",
  freshStartKeystoreWarningDetail:
    "O chaveiro recusou várias vezes. Começar do zero mantém seus dados antigos à parte.",
  freshStartWord: "começar do zero",
  freshStartTypePrompt: (word: string) => `Digite ${word} para continuar.`,
  freshStartFailed: (code: string): string => commandErrorMessage("pt-BR", code, "recovery.freshStartFailed"),
  accountRequired: "Este dispositivo precisa de recuperação",
  accountDetail: "Sua conta não pode ser usada neste dispositivo agora.",
  normalActionsBlocked:
    "Mensagens, Spaces e dispositivos ficam indisponíveis até então.",
  refresh: "Atualizar",
  refreshFailed: "Não foi possível atualizar o estado da conta.",
  restoreAddBackup: "Adicionar arquivo de backup",
  restoreBackupAdded: "Backup adicionado. Ele volta com sua conta; não precisa fazer mais nada.",
  restoreBackupFailed: (code: string) => commandErrorMessage("pt-BR", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "O backup mais novo é usado. Arquivos mais antigos precisam da sua confirmação.",
  restoreBackupNewestKept: "O backup verificado mais novo foi mantido para esta restauração.",
  restoreBackupOlderTitle: "Usar este arquivo de backup mais antigo?",
  restoreBackupOlderDetail: "Existe um backup mais novo. Este pode perder mudanças recentes.",
  restoreBackupUseOlder: "Usar arquivo mais antigo",
  restoreBackupKeepNewest: "Manter o backup mais novo",
  restoreBackupDateUnknown: "data indisponível",
  restoreBackupFileDetail: (name: string, date: string) => `${name} (arquivo modificado em ${date})`,
  restoreBackupWarning: "Não é uma garantia. Para segurança, exporte uma cópia ou pareie outro dispositivo.",
  restoreTitle: "Trazendo sua conta de volta",
  restorePhasePending: "Procurando seus dispositivos",
  restorePhaseFetching: "Trazendo suas mensagens e Spaces de volta",
  restorePhaseAuthorizing: "Autorizando este dispositivo",
  restorePhaseActivating: "Concluindo sua conta",
  restoreStartingEmpty: "Iniciando sua conta vazia",
  restoreWaitingForFriend: "Aguardando sua conta e depois perguntando ao seu amigo",
  restoreIncomplete: "Restauração incompleta",
  restoreRetrying: "Tentando de novo automaticamente.",
  restorePaused: "A restauração está pausada.",
  // Dropping a restore that installed nothing: wrong words, or history nobody answered.
  startOver: "Recomeçar",
  startOverHint: "Se as palavras de recuperação podem estar erradas, recomece e digite-as de novo.",
  startOverTitle: "Recomeçar a restauração?",
  startOverDetail:
    "Este dispositivo esquece as palavras de recuperação que você digitou. Nada muda na sua conta.",
  startOverFailed: (code: string): string => commandErrorMessage("pt-BR", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Alguns dados ainda estão chegando. Tentando de novo.",
  mailboxRecoveryIncomplete: "Alguns dados ainda estão chegando",
  restoreReason: (reason: string | null): string => commandErrorMessage("pt-BR", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  // The recovery words' Copy and Save (test round 1, J).
  wordsCopy: "Copiar",
  wordsCopyLabel: "Copiar as palavras de recuperação",
  wordsCopied: "Copiado",
  wordsSave: "Salvar",
  wordsSaveLabel: "Salvar as palavras de recuperação em um arquivo",
  wordsCopiedNote:
    "Copiado. Removido da área de transferência em 60 segundos; o histórico da área de transferência pode mantê-lo.",
  wordsCopyFailed: "Não foi possível copiar as palavras. Selecione-as e copie você mesmo.",
  wordsSaved: (destination: string) => `Salvo em ${destination}. Mantenha o arquivo off-line.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("pt-BR", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Palavras de recuperação do Yappers. Mantenha este arquivo seguro e nunca o compartilhe: qualquer pessoa que tenha estas palavras pode assumir sua conta.",
} as const;
