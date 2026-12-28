import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";


export const onboardingMessages = {
  refreshPairing: "Atualizar",
  pairingRefreshed: "Novo código de pareamento iniciado.",
  pairingOldCodeEnded: "O antigo não funciona mais.",
  // The pre-product frame and the stepper (design-system 10.13).
  progressLabel: "Progresso da configuração",
  stepChatMode: "Modo de conversa",
  stepPermissions: "Permissões",
  stepConnectionPrivacy: "Conexão",
  stepExperience: "Experiência",
  stepAccount: "Conta",
  stepPassword: "Senha",
  stepBackup: "Backup",
  stepProfile: "Perfil",
  stepReady: "Pronto",
  stepImport: "Importar",
  stepPair: "Parear",
  // Pick your experience (10.13.1).
  experienceTitle: "Escolha sua experiência",
  experienceSubtitle: "Você pode mudar seu visual em Configurações.",
  continue: "Continuar",
  // Permissions (phone only, decision 2026-10-25): asked once here, before the first call or message.
  permissionsTitle: "Permita o microfone e as notificações",
  permissionsLead: "Chamadas e salas de voz precisam do microfone, e as notificações trazem novas mensagens. Você pode mudar os dois depois em Configurações.",
  permissionMicrophone: "Microfone",
  permissionMicrophoneHint: "Para chamadas e salas de voz",
  permissionNotifications: "Notificações",
  permissionNotificationsHint: "Para mensagens enquanto o Yappers está fechado",
  permissionFullScreen: "Chamadas na tela bloqueada",
  permissionFullScreenHint: "Permite mostrar chamadas na tela bloqueada",
  permissionAllow: "Permitir",
  permissionAllowed: "Permitido",
  permissionOpenSettings: "Abrir Configurações",
  // Entry (10.13.2).
  welcomeTitle: "Boas-vindas ao Yappers",
  welcomeLead: "Comece do zero ou traga sua conta para este dispositivo.",
  backToExperience: "Voltar às experiências",
  createAccount: "Criar uma conta",
  createTitle: "Sou novo no Yappers",
  createDescription:
    "Crie uma conta e salve as 12 palavras de recuperação dela.",
  existingTitle: "Já tenho uma conta",
  existingDescription: "Traga sua conta para este dispositivo.",
  importWithSeed: "Usar palavras de recuperação",
  pairThisDevice: "Parear com outro dispositivo",
  preparing: "Preparando",
  entryFailed: "Não deu certo",
  // Create and backup (10.13.3).
  backupTitle: "Suas palavras de recuperação",
  backupWarningTitle: "Mantenha estas palavras em segredo",
  backupWarningBody:
    "Elas são o seu único backup, e qualquer pessoa que as tenha é dona da sua conta.",
  seedWords: "Palavras de recuperação",
  hideWords: "Ocultar palavras",
  hideWordsShort: "Ocultar",
  showWordsShort: "Mostrar",
  backedUp: "Anotei as palavras",
  returnToWords: "Voltar às palavras",
  verifyTitle: "Confira seu backup",
  verifyDetail: "Digite as palavras nestas posições a partir da sua lista.",
  wordPosition: (position: number) => `Palavra ${position}`,
  wordCheckPlaceholder: "Digite a palavra",
  wordCheckHelp: "Digite cada palavra exatamente como aparece na sua lista.",
  showWord: "Mostrar palavra",
  verifying: "Verificando",
  backupOpening: "Abrindo suas palavras de recuperação\u2026",
  backupResumeFailed: "Não foi possível reabrir suas palavras",
  // Import (10.13.4).
  importTitle: "Importar com palavras de recuperação",
  importSecurityNote:
    "Restaura sua conta e o acesso de administrador. As mensagens não são incluídas.",
  importSpacesNote:
    "Os Spaces voltam conforme seus outros dispositivos sincronizam, ou pelo link de convite de qualquer membro.",
  importSourceTitle: "Onde estão seus dados?",
  importSourceLead:
    "Suas palavras trazem a conta de volta; escolha de onde vêm as mensagens, os Spaces e as configurações.",
  importSourceDevice: "Outro dispositivo está on-line",
  importSourceDeviceHint: "Sincronize de um dispositivo que já está conectado a esta conta.",
  importSourceFriend: "Um amigo de confiança tem um backup",
  importSourceFriendHint: "Peça ao amigo que guarda uma cópia criptografada da sua conta.",
  importSourceFile: "Tenho um arquivo de backup",
  importSourceFileHint: "Abra o arquivo que você exportou do Yappers.",
  importSourceEmpty: "Começar vazio",
  importSourceEmptyHint: "Entre na conta agora; seus dispositivos e a cópia de um amigo sincronizam depois.",
  seedWordLabel: (position: number) => `Palavra ${position}`,
  seedPasteHint: "Cole uma frase completa ou digite cada palavra.",
  seedLengthLabel: "Número de palavras",
  seedLengthOption: (count: number) => `${count} palavras`,
  seedWordCount: (count: number) => `${count} de 12 ou 24 palavras`,
  seedWordCountRequirement: "Digite exatamente 12 ou 24 palavras de recuperação.",
  seedWordStructureRequirement: "Use palavras em inglês, sem números nem pontuação.",
  showSeedWords: "Mostrar palavras",
  clearSeedWords: "Limpar",
  clearSeedConfirmTitle: "Limpar as palavras digitadas?",
  clearSeedConfirmBody: "Todas as palavras que você digitou nesta tela são removidas.",
  clearSeedConfirmAction: "Limpar palavras",
  leaveImportConfirmTitle: "Voltar e limpar as palavras?",
  leaveImportConfirmBody: "Todas as palavras que você digitou nesta tela são removidas quando você sair.",
  leaveImportConfirmAction: "Voltar",
  importing: "Importando",
  import: "Importar",
  // Profile setup (10.13.6).
  profileSetupTitle: "Configure seu perfil",
  profileSetupLead: "Adicione o nome que as pessoas veem. Foto, Sobre e Status são opcionais.",
  profilePreviewName: "Seu nome de exibição",
  displayName: "Nome de exibição",
  displayNamePlaceholder: "Seu nome ou um apelido",
  displayNameHelp: "As pessoas que você adiciona veem este nome. Você pode mudá-lo depois.",
  displayNameRequired: "Adicione um nome para continuar.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "Sobre",
  aboutPlaceholder: "Uma linha sobre você",
  aboutHelp: "Opcional. Seus contatos aceitos veem.",
  profileStatus: "Status do perfil",
  profileStatusPlaceholder: "Disponível, ocupado ou o seu",
  profileStatusHelp: "Escolha um ou digite o seu, com até 15 caracteres.",
  profileStatusOptions: "Abrir opções de status do perfil",
  profileStatusTemplates: ["Disponível", "Ocupado", "Focado", "Ausente"],
  profileStatusSuggested: "Sugerido",
  profileStatusCustom: "Personalizado",
  profileStatusClear: "Limpar status",
  profileStatusUseCustom: (value: string) => `Usar \u201c${value}\u201d`,
  profileStatusOptionCount: (count: number) => {
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(count) === "one" ? "opção disponível" : "opções disponíveis"}`;
  },
  profileStatusChooseCustom: "Escolha o status personalizado na lista antes de salvar.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} caracteres`,
  profilePrivacy:
    "Seu nome pode ser visto por qualquer pessoa. Sobre e status são só para amigos.",
  saveProfile: "Salvar perfil",
  // Finalization and the handoff (10.13.7).
  finalizationTitle: "Seu Yappers está pronto",
  finalizationDetail: "Verificado neste dispositivo.",
  finalizationIdentity: "Identidade",
  finalizationIdentityReady: "A identidade da conta está pronta",
  finalizationDevice: "Este dispositivo",
  finalizationDeviceSecured: "Este dispositivo está pronto",
  finalizationDeviceAttention: "Este dispositivo precisa de atenção",
  finalizationStorage: "Armazenamento local",
  finalizationStorageReady: "O armazenamento está pronto",
  finalizationStorageDegraded: "O armazenamento precisa de atenção",
  finalizationStorageUnavailable: "O armazenamento não está disponível",
  finalizationNetwork: "Rede",
  finalizationNetworkUnconfigured: "Rede não configurada",
  finalizationNetworkWaiting: "A rede está aguardando a conta",
  finalizationNetworkStarting: "A rede está iniciando",
  finalizationNetworkReady: "A rede está pronta",
  finalizationNetworkError: "A rede informou um erro",
  finalizationNetworkStopped: "A rede está parada",
  finalizationNetworkNonBlocking: "O Yappers funciona off-line, então você não precisa esperar.",
  finalizationPreparing: "Abrindo sua conta\u2026",
  finalizationContinue: "Entrar no Yappers",
  handoffFrom: "Boas-vindas",
  handoffTo: "Início",
  // Pairing, the joiner side (10.13.5).
  deviceNameLabel: "Dê um nome a este dispositivo",
  pairDeviceHeading: "Parear este dispositivo",
  pairDeviceDetail:
    "No seu outro dispositivo, abra Dispositivos e escolha Parear dispositivo. Um celular escaneia este QR; um computador digita o código curto.",
  scanCodeStep: "Mostre um código no seu outro dispositivo (Dispositivos, Parear dispositivo, Mostrar um código), depois escaneie-o ou digite o código curto aqui.",
  codeConnectingStep: "Alcançando seu outro dispositivo com o código dele. Mantenha o código aberto lá.",
  enterOtherCode: "Digite um código do seu outro dispositivo",
  enterOtherCodeHint: "O código curto (XXXXX-XXXXX) ou o código longo.",
  showCodeInstead: "Mostrar um código",
  reachingOtherDevice: "Alcançando seu outro dispositivo…",
  pairingQrCode: "Código QR de pareamento do dispositivo",
  comparisonTitle: "Confira as palavras",
  comparisonJoinerStep: "Seu outro dispositivo mostra quatro palavras. Continue só se forem iguais.",
  comparisonJoinerAccount: "Entrando",
  comparisonNoName: "Nenhum nome definido",
  comparisonMatch: "Elas coincidem",
  comparisonMismatch: "Elas não coincidem",
  comparisonJoinerConfirmed: "Agora confirme no seu outro dispositivo.",
  comparisonWhy: "Por que palavras?",
  comparisonWhyBody:
    "Palavras iguais significam que seus dois dispositivos estão falando um com o outro, não com alguém que copiou seu código. Não há palavras no outro dispositivo? Escolha \"Elas não coincidem\".",
  pairingCode: "Código de pareamento",
  copyPairingCode: "Copiar",
  pairingCodeCopied: "Copiado",
  pairingCodeCopyFailed: "Não foi possível copiar o código de pareamento.",
  expiresIn: (countdown: string) => `Expira em ${countdown}`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "O código de pareamento expira em menos de um minuto.";
      case "thirty_seconds":
        return "O código de pareamento expira em menos de 30 segundos.";
      case "ten_seconds":
        return "O código de pareamento expira em menos de 10 segundos.";
      case "expired":
        return "O código de pareamento expirou.";
    }
  },
  codeExpired: "Este código expirou",
  accountSyncing: "Atualizando com seu dispositivo",
  accountSyncingDetail:
    "Seu perfil e seus amigos estão vindo do seu outro dispositivo.",
  devicePreparing: "Instalando",
  devicePreparingDetail: "Configurando este dispositivo com segurança.",
  pairingCancelling: "Cancelando o pareamento",
  pairingCancellingDetail: "Limpando este pareamento.",
  pairingInterrupted: "O pareamento foi interrompido",
  pairingDiscardDetail: "Descarte este pareamento inacabado antes de começar de novo.",
  discardPairing: "Descartar pareamento",
  retryPairingDiscard: "Tentar limpar de novo",
  pauseSync: "Pausar sincronização",
  resumeSync: "Continuar sincronização",
  historyUnavailable: "Coloque um dos seus outros dispositivos on-line para recuperar o histórico da conta.",
  pairingApprovalReceived: "Aprovação recebida. Mantenha o outro dispositivo aberto e continue a sincronização aqui.",
  pairingApprovalUnconfirmed: "Este dispositivo ainda não recebeu a aprovação. Continue se o outro dispositivo aprovou, ou volte à configuração e pareie de novo.",
  pairingReturnTitle: "Voltar à configuração?",
  pairingReturnDetail: "O pareamento incompleto e suas chaves serão removidos deste dispositivo. Os dados nos outros dispositivos serão mantidos. Se este dispositivo ainda estiver na lista, remova-o antes de parear novamente.",
  pairingReturnToSetup: "Voltar à configuração",
  syncCanResume: "A sincronização pode continuar de onde parou.",
  resume: "Continuar",
  retry: "Tentar de novo",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "O pareamento expirou";
      case "source_unavailable":
        return "Outro dispositivo não encontrado";
      case "device_limit":
        return "Limite de dispositivos atingido";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "Pareamento interrompido";
      case "keystore_unavailable":
        return "Este dispositivo não consegue guardar suas chaves";
      case "interrupted":
        return "O pareamento foi interrompido";
      case "withdrawn":
        return "Aprovação de pareamento retirada";
      case "sync_refused":
        return "A sincronização não terminou";
      case "failed":
        return "Não foi possível concluir o pareamento";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Seu outro dispositivo informa que este dispositivo foi removido ou que a aprovação foi retirada. Volte à configuração para parear novamente."
      : reason === "sync_refused"
        ? "Parte da sua conta não sincronizou. Mantenha os dois dispositivos abertos na versão mais recente do Yappers e continue."
        : commandErrorMessage("pt-BR", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("pt-BR", code, "onboarding.error"),
} as const;
