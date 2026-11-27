// Turkish catalog mirror of ../en/createForms.ts (see that file's own doc).

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";
import type { MessageCatalog } from "../../types";

export const createFormsMessages: MessageCatalog["createForms"] = {
  nameTooLong: "Bu ad çok uzun.",
  tryAgain: "Tekrar dene",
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
    `Bu seçim kaydedilemedi. ${reason} Tekrar dene ya da Space ayarlarından değiştir.`,

  iconLabel: "Space simgesi",
  iconHint: "PNG ya da JPEG, en fazla 512 KB. Space'teki herkes görür.",
  iconChoose: "Görsel seç",
  iconChange: "Görseli değiştir",
  iconRemove: "Görseli kaldır",
  iconSaveFailed: (reason: string) =>
    `Simge kaydedilemedi. ${reason} Tekrar dene ya da Space ayarlarından ekle.`,

  defaultChannelsFailedTitle: "İlk kanallar eklenemedi",
  defaultChannelsFailed: (reason: string) =>
    `${reason} Kanalları kanal listesinden ekleyebilirsin.`,

  categoryLabel: "Kategori",
  categoryNone: "Kategorisiz",
  categoryNotSyncedNote: "Bu kanal, kategorinin izinlerini bir yönetici uygulayana kadar almaz.",
  channelNotSyncedToast: "Kanal oluşturuldu ama kategorinin izinlerini almadı; bir yönetici uygulayabilir.",
  categorySaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama kategoriye taşınamadı. ${reason} Listeden taşıyabilirsin.`,
  privateDescription:
    "Yalnızca seçtiğin üye ve roller okuyup yazar. Sahip ve yöneticiler hep girebilir.",

  channelSettingsTitle: "Kanal ayarları",
  channelSettingsHint: "İsteğe bağlı. Sonradan değiştirebilirsin.",
  optional: "İsteğe bağlı",
  topicSaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama konusu kaydedilemedi. ${reason} Kanal ayarlarından ayarlayabilirsin.`,
  slowModeSaveFailed: (reason: string) =>
    `Kanal oluşturuldu ama yavaş modu kaydedilemedi. ${reason} Kanal ayarlarından ayarlayabilirsin.`,

  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Metin kanalı";
      case "voice":
        return "Ses kanalı";
      case "announcement":
        return "Duyuru kanalı";
      case "app":
        return "Uygulama odası";
      case "forum":
        return "Forum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Mesajlar ve dosyalar";
      case "voice":
        return "Sesli konuş";
      case "announcement":
        return "Herkes okur, seçilenler yazar";
      case "app":
        return "Buradaki herkes için tek Yapp";
      case "forum":
        return "Üyelerin tartışabildiği gönderiler";
    }
  },
  writersLegend: "Kimler yazabilir",
  writersDescription:
    "Herkes okur. Sen, sahip ve yöneticiler hep yazabilir; aşağıdan ekle.",
  channelIconLabel: "Simge",
  channelIconNone: "Simge yok",
  channelIconChoose: "Simge seç",
  channelIconChange: "Simgeyi değiştir",
  channelIconRemove: "Simgeyi kaldır",
  channelIconMissing: "Bu simge artık yok. Başkasını seç ya da kaldır.",
  channelIconSaving: "Simge kaydediliyor…",
  channelIconSaveFailed: (reason: string) => `Simge kaydedilemedi. ${reason}`,
};
