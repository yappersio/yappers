// Accounts on this device (#156): the switcher in the identity strip, the
// switch status, Settings › Accounts, its rename and remove copy, and the
// routed-wake and startup words the later screens use.

export const accountsMessages = {
  menu: {
    switch: "Trocar de conta",
    add: "Adicionar conta",
    manage: "Gerenciar contas",
  },
  status: {
    switching: (label: string): string => `Trocando para ${label}…`,
    preparing: "Preparando a conta…",
    busy: "Essa conta ainda está fechando. Tente de novo em um instante.",
  },
  tip: {
    oneOnline:
      "Uma conta fica on-line por vez. As outras recebem mensagens e se atualizam quando você volta.",
    wait: "As mensagens esperam até 30 dias por uma conta que você não está usando.",
  },
  confirm: {
    call: {
      title: "Trocar e sair da chamada?",
      body: "Sua chamada, canal de voz ou compartilhamento de tela termina primeiro.",
      ok: "Trocar",
      cancel: "Continuar aqui",
    },
    setup: {
      title: "Trocar enquanto a configuração está em andamento?",
      body: "A configuração para e continua quando você voltar para esta conta.",
    },
  },
  rename: {
    label: "Nome neste dispositivo",
    tip: "Só você vê este nome.",
    toast: "Nome salvo",
  },
  row: {
    lastUsed: (time: string): string => `Usada pela última vez ${time}`,
    attention: "Precisa de atenção",
    setup: "Ainda não configurada",
    unnamed: "Conta sem nome",
    pushWaiting: "Nova atividade",
  },
  remove: {
    title: (label: string): string => `Remover ${label} deste dispositivo?`,
    body:
      "As mensagens e chaves dela neste dispositivo são excluídas. Para voltar, você precisa das suas palavras de recuperação ou de outro dispositivo.",
    ok: "Remover",
    inactive: "Troque para esta conta para removê-la.",
    offline: "Não foi possível desativar as notificações dela. Remover mesmo assim?",
    toast: "Conta removida",
    oldData: {
      title: (label: string): string => `Apagar também os dados antigos guardados de ${label}?`,
      body:
        "Começar do zero guardou neste computador os dados anteriores desta conta. Remover a conta também apaga esses dados antigos e as chaves deles, e Recuperar dados não poderá mais lê-los.",
      ok: "Apagar também os dados antigos",
    },
  },
  section: "Contas",
  whileInactive: {
    label: "Enquanto não estiver em uso",
    off: "Desativado",
    offHint: "Só notificações push chegam a ela.",
    light: "Avisos",
    lightHint: "Mensagens e chamadas chegam e notificam você.",
    seeder: "Avisos e compartilhamento",
    seederHint:
      "Também mantém os Spaces e arquivos dela disponíveis para outras pessoas. Usa um pouco de banda e pausa em bateria ou redes com limite de dados. Aparece on-line se você compartilhar seu status.",
    lockedHint: "Contas com senha do app só recebem notificações push.",
    unavailableHint: "Só notificações push chegam a ela por enquanto.",
    linkHint: "Pessoas nos seus Spaces podem ver que essas contas estão no mesmo dispositivo.",
  },
  startup: {
    other: "Usar outra conta",
    remove: "Remover esta conta deste dispositivo",
  },
  onboarding: {
    back: (label: string): string => `Voltar para ${label}`,
  },
  picker: {
    title: "Escolha uma conta",
    lead: "Escolha a conta para abrir. Você ainda recebe notificações de mensagens das outras.",
    add: "Adicionar conta",
    start: "Iniciar",
    autoOpen: "Abrir ao iniciar",
    autoOpenFor: (label: string): string => `Abrir ${label} ao iniciar`,
    autoOpenHint: "Abre esta conta assim que o Yappers iniciar.",
    empty: "Nenhuma conta neste dispositivo ainda.",
    unread: (count: number): string => `${count} não lidas`,
    open: (label: string): string => `Iniciar ${label}`,
  },
  duplicate: "Esta conta já está neste dispositivo.",
  notice: {
    activity: (label: string): string => `Nova atividade · ${label}`,
    call: (label: string): string => `Chamada em ${label}`,
    other: "Outra conta pode ter novas mensagens",
  },
  deadhandShortcut: "Funciona enquanto esta conta for a que está em uso.",
};
