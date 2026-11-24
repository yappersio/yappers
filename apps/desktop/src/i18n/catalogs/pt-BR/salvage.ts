// The recovery flow and Settings > Storage's old data (design: data-recovery-mode.md). The
// backend's category labels are English data, never shown; these keys word them. A category's
// note code picks its line here; no host text is shown.
export const salvageMessages = {
  offerTitle: "Recupere seus dados antigos",
  offerStep: "Seus dados antigos foram guardados à parte. Nada foi excluído.",
  offerDetail:
    "A recuperação lê a pasta antiga sem alterá-la. A pasta fica até você excluí-la em Configurações > Armazenamento.",
  recover: "Recuperar dados",
  notNow: "Agora não",
  scanTitle: "Lendo seus dados antigos",
  scanning: "Lendo seus dados antigos…",
  scanningDetail: "A pasta antiga só é lida. Isso pode levar um momento.",
  foundTitle: "O que encontramos",
  foundResult: "Escolha o que trazer de volta.",
  importingTitle: "Trazendo seus dados de volta",
  importingStep: (done: string) => {
    const count = Number(done.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${done} ${plural.select(count) === "one" ? "categoria concluída" : "categorias concluídas"}.`;
  },
  importingHint: "Você pode continuar usando o Yappers enquanto isso.",
  importSelected: "Recuperar selecionados",
  requiredLabel: "Obrigatório",
  stateAvailable: "Disponível",
  stateRecovered: "Recuperado",
  stateNotImported: "Não recuperado",
  stateFailed: "Não foi possível recuperar",
  stateAnotherVersion: "Gravado por outra versão, não pode ser lido",
  stateUnreadable: "Não foi possível ler",
  stateNotFound: "Não encontrado nos dados antigos",
  noteAccountAlreadyRestored: "Já está neste dispositivo",
  noteDatabaseUnreadable: "Não foi possível ler o banco de dados antigo",
  noteFileIndexUnreadable: "Não foi possível ler a lista de arquivos antiga",
  noteFileStoreMissing: "Os arquivos antigos estão faltando",
  noteReissuedAfterDeviceChange: "Reemitido automaticamente",
  stateNeedsAccountKey: "Precisa da chave da conta",
  stateNeedsOldDeviceKey: "Precisa da chave do dispositivo antigo",
  stateAfterAccountRestored: "Depois que a conta for restaurada",
  stateRead: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(value) === "one" ? "lido" : "lidos"}`;
  },
  stateDamaged: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(value) === "one" ? "linha danificada será ignorada" : "linhas danificadas serão ignoradas"}`;
  },
  stateSkipped: (count: string) => {
    const value = Number(count.replace(/\D/g, ""));
    const plural = new Intl.PluralRules("pt-BR");
    return `${count} ${plural.select(value) === "one" ? "ignorado" : "ignorados"}`;
  },
  categoryKeys: "Chaves da conta e do dispositivo",
  categoryProfile: "Perfil",
  categoryFriends: "Amigos",
  categoryBlocks: "Pessoas bloqueadas e ignoradas",
  categorySpaces: "Spaces",
  categoryDmHistory: "Histórico de mensagens diretas",
  categoryBackupBuddies: "Amigos de confiança",
  categoryHeldCopies: "Backups que você guarda para amigos",
  categorySettings: "Configurações",
  categorySentFiles: "Arquivos que você enviou",
  passwordLabel: "Senha antiga do app",
  passwordDescription: "A senha que protegia os dados antigos neste dispositivo.",
  rootMissingTitle: "A chave da conta não está neste dispositivo",
  rootMissingDetail:
    "Este dispositivo tem a própria chave, mas a chave da conta nunca foi armazenada aqui. Restaure a conta com suas palavras de recuperação ou pareie outro dispositivo.",
  rootMissingLocal: "Só as configurações podem ser recuperadas até então.",
  rootMissingAccount: "Mensagens, arquivos e configurações ainda podem ser recuperados.",
  skip: "Pular",
  skipTitle: "Parar a recuperação?",
  skipDetail:
    "Seus dados antigos ficam na pasta. Você pode recuperá-los depois em Configurações > Armazenamento.",
  skipConfirm: "Parar recuperação",
  keepRecovering: "Continuar recuperando",
  doneTitle: "Recuperação concluída",
  doneLead: "Seus dados antigos ficam em uma pasta separada até você excluí-la.",
  openSettings: "Abrir Configurações > Armazenamento",
  summary: (read: string, damaged: string, skipped: string): string => {
    const plural = new Intl.PluralRules("pt-BR");
    const readCount = Number(read.replace(/\D/g, ""));
    const damagedCount = Number(damaged.replace(/\D/g, ""));
    const skippedCount = Number(skipped.replace(/\D/g, ""));
    const parts = [plural.select(readCount) === "one" ? `${read} item recuperado.` : `${read} itens recuperados.`];
    if (damaged !== "0") {
      parts.push(plural.select(damagedCount) === "one" ? `${damaged} linha danificada ignorada.` : `${damaged} linhas danificadas ignoradas.`);
    }
    if (skipped !== "0") {
      parts.push(plural.select(skippedCount) === "one" ? `${skipped} item ignorado.` : `${skipped} itens ignorados.`);
    }
    return parts.join(" ");
  },
  failedTitle: "Recuperação interrompida",
  retryRemaining: "Tentar de novo",
  stoppedTitle: "Recuperação interrompida",
  stoppedLead:
    "Seus dados antigos continuam guardados à parte. Você pode recuperá-los depois em Configurações > Armazenamento.",
  unavailableTitle: "Nenhum dado antigo encontrado",
  unavailableLead: "Não há pasta de dados antigos para recuperar neste dispositivo.",
  failureGeneric: "Não foi possível concluir a recuperação. Tente de novo.",
} as const;
