import type { MessageCatalog } from "../../types";

/** Başlık çubuğundaki İndirilenler menüsü ve inen bir dosyanın kartındaki ilerleme satırı. */
export const downloadsMessages: MessageCatalog["downloads"] = {
  title: "İndirilenler",
  running: "İniyor",
  ended: "Bitti",
  empty: "Henüz indirme yok",
  clear: "Bitenleri temizle",
  open: "Aç",
  save: "Kaydet",
  showInFolder: "Klasörde göster",
  cancel: "İndirmeyi iptal et",
  failed: "Başarısız",
  cancelled: "İptal edildi",
  fromDm: (peer: string) => `Özel mesaj · ${peer}`,
  fromSpace: (space: string, channel: string) => `${space} · #${channel}`,
  speed: (size: string) => `${size}/sn`,
  percent: (value: string) => `%${value}`,
  waitingFor: (name: string) => `${name} bekleniyor`,
  waitingForOwnDevice: "Diğer cihazın bekleniyor",
};
