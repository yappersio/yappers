/** Encaminhar e os menus de arquivo. */
export const forwardMessages = {
  forwarded: "Encaminhada",

  forward: "Encaminhar",
  forwardFile: "Encaminhar arquivo",
  copyImage: "Copiar imagem",
  imageCopied: "Imagem copiada",
  copyImageFailed: "Não foi possível copiar a imagem.",
  saveAs: "Salvar como…",
  fileActions: "Arquivo",

  title: "Encaminhar para",
  search: "Buscar conversas",
  clearSearch: "Limpar busca",
  resultCount: (count: number): string => (count === 1 ? "1 conversa" : `${count} conversas`),
  noMatch: (query: string): string => (query === "" ? "Ainda não há conversas para encaminhar." : `Nenhuma conversa corresponde a "${query}".`),
  loading: "Carregando conversas…",
  listLabel: "Conversas para encaminhar",
  people: "Pessoas",
  groups: "Grupos",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${count} de ${limit} escolhidas`,
  limitReached: (limit: number): string => `Você pode encaminhar para até ${limit} conversas de uma vez.`,
  send: "Encaminhar",
  sendTo: (count: number): string => (count === 1 ? "Encaminhar para 1 conversa" : `Encaminhar para ${count} conversas`),
  cancel: "Cancelar",
  sending: "Encaminhando…",

  sent: (count: number): string => (count === 1 ? "Encaminhada para 1 conversa" : `Encaminhada para ${count} conversas`),
  partlyFailed: (failed: number, total: number): string => `Não foi possível encaminhar para ${failed} de ${total} conversas.`,
  failed: "Não foi possível encaminhar a mensagem.",

  downloadFirstTitle: "Baixar os arquivos primeiro?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "Um arquivo desta mensagem ainda não está neste dispositivo. Encaminhar envia a sua própria cópia, então ele é baixado primeiro."
      : `${count} arquivos desta mensagem ainda não estão neste dispositivo. Encaminhar envia as suas próprias cópias, então eles são baixados primeiro.`,
  downloadFirstConfirm: "Baixar",
  downloadFailed: "Um arquivo não pôde ser baixado, então nada foi encaminhado.",
};
