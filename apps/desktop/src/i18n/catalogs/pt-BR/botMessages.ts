import type { MessageCatalog } from "../../types";

/**
 * Os cartões e botões de um bot numa mensagem (docs/design/bot-accounts.md).
 */
export const botMessagesMessages: MessageCatalog["botMessages"] = {
  card: "Cartão",
  actions: (bot: string): string => `Ações de ${bot}`,
  waiting: "Esperando o bot",
  noResponse: (bot: string): string => `${bot} não respondeu`,
  failed: {
    unknown_method: (_bot: string): string => "O bot não trata isso.",
    invalid_params: (_bot: string): string => "O bot não conseguiu ler isso.",
    forbidden: (_bot: string): string => "Você não pode usar isso aqui.",
    rate_limited: (_bot: string): string => "Vá um pouco mais devagar e tente de novo.",
    host_unavailable: (bot: string): string => `${bot} não está disponível agora.`,
    timeout: (bot: string): string => `${bot} não respondeu`,
    internal: (bot: string): string => `${bot} não conseguiu tratar isso.`,
  },
  onlyYou: "Só você pode ver isto",
  dismiss: "Dispensar",
  choose: "Escolher",
  send: "Enviar",
  pickRange: (min: number, max: number): string => `Escolha de ${min} a ${max}`,
  pickOne: "Escolha um",
  openLink: (url: string): string => `Abrir link: ${url}`,
  fields: "Detalhes",
  cardFailed: "Não foi possível mostrar este cartão.",
  thumbnail: "Imagem",
};
