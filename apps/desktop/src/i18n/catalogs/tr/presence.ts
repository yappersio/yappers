import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/presence.ts.

export const presenceMessages: MessageCatalog["presence"] = {
  typing: {
    one: " yazıyor…",
    comma: ", ",
    and: " ve ",
    two: " yazıyor…",
    several: "Birkaç kişi yazıyor…",
  },
  settings: {
    groupTitle: "Çevrimiçi ve yazıyor bilgisi",
    groupDescription: "Yalnızca bu cihaz için.",
    shareStatus: "Çevrimiçi olduğumu göster",
    shareStatusDescription:
      "Space üyeleri bu cihazın çevrimiçi olduğunu ve son görülmeni görür. Kapalıysa çevrimdışı görünürsün, son görülmen paylaşılmaz.",
    typingIndicators: "Yazıyor göstergesi",
    typingIndicatorsDescription:
      "Başkaları yazarken gör, sen yazarken onlar görsün. Kapalıysa bu cihaz yazıyor bilgisini ne gönderir ne gösterir.",
    hiddenNote:
      "Doğrudan bağlı olduğun üyeler bağlı olduğunu yine de görebilir.",
    loadFailedTitle: "Çevrimiçi ayarları yüklenemedi",
    loadFailed: "Bu cihazın çevrimiçi ayarları okunamadı.",
    saveFailedTitle: "Bu değişiklik kaydedilemedi",
    saveFailedApplied:
      "Yappers yeniden başlayana kadar geçerli; sonra kayıtlı ayara döner.",
    saveFailedUnchanged: "Hiçbir şey değişmedi.",
    saveFailedUnknown:
      "Ayarlar güncel olmayabilir. Kontrol etmek için bu sayfayı yeniden aç.",
  },
};
