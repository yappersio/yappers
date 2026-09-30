// Turkish catalog mirror of ../en/createForms.ts (see that file's own doc).

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const createFormsMessages: MessageCatalog["createForms"] = {
  nameTooLong: "Bu ad çok uzun.",
  tryAgain: "Yeniden dene",
  skip: "Atla",

  admissionLegend: "Kimler katılabilir",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Davetle";
      case "approval":
        return "Onaylı";
      case "open":
        return "Herkese açık";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Yalnızca davetli kişiler katılabilir.";
      case "approval":
        return "Katılma isteklerini üyeler onaylar.";
      case "open":
        return "Bağlantıya sahip herkes katılabilir.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Bu seçim kaydedilemedi. ${reason} Yeniden dene ya da Space ayarlarından değiştir.`,

  iconLabel: "Space simgesi",
  iconHint: "PNG ya da JPEG, en fazla 512 KiB. Space'teki herkes görür.",
  iconChoose: "Görsel seç",
  iconChange: "Görseli değiştir",
  iconRemove: "Görseli kaldır",
  iconSaveFailed: (reason: string) =>
    `Simge kaydedilemedi. ${reason} Yeniden dene ya da Space ayarlarından ayarla.`,

  defaultChannelsFailedTitle: "Space hazır ama ilk kanalları eklenemedi",
  defaultChannelsFailed: (reason: string) =>
    `${reason} Kanalları kanal listesinden ekleyebilirsin.`,

  categoryLabel: "Kategori",
  categoryNone: "Kategorisiz",
  categorySaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama bu kategoriye taşınamadı. ${reason} Yeniden dene ya da kanal listesinden taşı.`,
  privateDescription:
    "Yalnızca seçtiğin üyeler ve roller okur ve yazar. Sahip ve yöneticiler her zaman erişebilir.",

  channelKindLabel: (kind: "text" | "voice" | "announcement"): string => {
    switch (kind) {
      case "text":
        return "Metin kanalı";
      case "voice":
        return "Ses kanalı";
      case "announcement":
        return "Duyuru kanalı";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement"): string => {
    switch (kind) {
      case "text":
        return "Mesajlar ve dosyalar";
      case "voice":
        return "Canlı konuş";
      case "announcement":
        return "Herkes okur, seçilenler yazar";
    }
  },
  writersLegend: "Kimler yazabilir",
  writersDescription:
    "Space'teki herkes okuyabilir. Sen, sahip ve yöneticiler her zaman yazabilir; aşağıdan rol ya da üye ekle.",
  channelIconLabel: "Simge",
  channelIconDescription: "Kanal adının önünde görünür. İsteğe bağlı.",
  channelIconNone: "Simge yok",
  channelIconChoose: "Simge seç",
  channelIconChange: "Simgeyi değiştir",
  channelIconRemove: "Simgeyi kaldır",
  channelIconMissing: "Bu simge artık simge kitaplığında yok. Başka bir tane seç ya da kaldır.",
  channelIconSaving: "Simge kaydediliyor…",
  channelIconSaveFailed: (reason: string) => `Simge kaydedilemedi. ${reason}`,
};
