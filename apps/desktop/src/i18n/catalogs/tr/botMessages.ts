import type { MessageCatalog } from "../../types";

/**
 * Bir mesajdaki bot kartları ve düğmeleri (docs/design/bot-accounts.md).
 */
export const botMessagesMessages: MessageCatalog["botMessages"] = {
  card: "Kart",
  actions: (bot: string): string => `${bot} eylemleri`,
  waiting: "Bot bekleniyor",
  noResponse: (bot: string): string => `${bot} yanıt vermedi`,
  failed: {
    unknown_method: (_bot: string): string => "Bot bunu işlemiyor.",
    invalid_params: (_bot: string): string => "Bot bunu okuyamadı.",
    forbidden: (_bot: string): string => "Bunu burada kullanamazsın.",
    rate_limited: (_bot: string): string => "Biraz yavaşla ve yeniden dene.",
    host_unavailable: (bot: string): string => `${bot} şu an kullanılamıyor.`,
    timeout: (bot: string): string => `${bot} yanıt vermedi`,
    internal: (bot: string): string => `${bot} bunu işleyemedi.`,
  },
  onlyYou: "Bunu yalnızca sen görüyorsun",
  dismiss: "Kapat",
  choose: "Seç",
  send: "Gönder",
  pickRange: (min: number, max: number): string => `${min} ile ${max} arası seç`,
  pickOne: "Birini seç",
  openLink: (url: string): string => `Bağlantıyı aç: ${url}`,
  fields: "Ayrıntılar",
  cardFailed: "Bu kart gösterilemedi.",
  thumbnail: "Resim",
};
