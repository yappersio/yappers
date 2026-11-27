import type { MessageCatalog } from "../../types";

/**
 * Botların eğik çizgi komutları (docs/design/bot-accounts.md).
 */
export const botCommandsMessages: MessageCatalog["botCommands"] = {
  listLabel: "Bot komutları",
  optionLabel: (command: string, bot: string): string => `/${command}, ${bot}`,
  pick: "Seç",
  yes: "Evet",
  no: "Hayır",
  optional: "İsteğe bağlı",
  run: "Çalıştır",
  forBot: (bot: string): string => `${bot} yanıtlar`,
  problem: {
    required: "Bunu doldur",
    integer: "Tam sayı gir",
    number: "Sayı gir",
    choice: "Seçeneklerden birini seç",
    boolean: "Evet ya da hayır seç",
  },
  usedLine: (command: string): string => `/${command} kullandı`,
  cardTitle: "Komutlar",
  cardEmpty: "Bu botun komutu yok.",
  cardLoading: "Komutlar yükleniyor",
  cardUnavailable: "Komutları şu an alınamıyor.",
  runCommand: (command: string): string => `/${command} çalıştır`,
  cannotRun: "Daha yeni bir Yappers gerekiyor",
  permissionsTitle: "Burada neler yapabilir",
  permissionsAll: "Her şeyi: burada yönetici.",
  permissionsNone: "Yalnızca her üyenin yapabildiklerini.",
};
