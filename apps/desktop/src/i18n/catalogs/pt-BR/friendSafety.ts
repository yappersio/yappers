export const friendSafetyMessages = {
  verify: "Verificar palavras de segurança",
  title: "Palavras de segurança",
  tipLabel: "O que as palavras de segurança verificam",
  tip: (name: string) =>
    `Compare as duas linhas de seis palavras com ${name}. Se coincidirem, ninguém trocou a chave da conta.`,
  yourWords: "Suas palavras",
  friendWords: (name: string) => `Palavras de ${name}`,
  intro: (name: string) =>
    `Compare as duas linhas com ${name} pessoalmente ou em uma chamada. Se coincidirem, não há ninguém no meio.`,
  match: "Coincidem — marcar como verificado",
  mismatch: "Não coincidem",
  mismatchTitle: "Ainda não confie nesta conversa",
  mismatchBody:
    "As palavras não coincidem. Alguém pode ter trocado a chave da conta. Verifique como você conseguiu o código e remova o amigo se não tiver certeza.",
  close: "Fechar",
  verified: "Verificado",
  verifiedBody: "Estas palavras coincidiram. Você pode verificá-las de novo quando quiser.",
  removeVerification: "Remover verificação",
  loading: "Lendo as palavras de segurança…",
  loadFailed: "Não foi possível ler as palavras de segurança.",
  saveFailed: "Essa mudança não foi salva.",
};
