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
      "Space üyeleri çevrimiçi olduğunu ve son görülmeni görür.",
    typingIndicators: "Yazıyor göstergesi",
    typingIndicatorsDescription:
      "Başkaları yazarken gör, sen yazarken onlar görsün.",
    hiddenNote:
      "Doğrudan bağlı olanlar yine de çevrimiçi olduğunu anlayabilir.",
    loadFailedTitle: "Ayarlar yüklenemedi",
    loadFailed: "Bu cihazın çevrimiçi ayarları okunamadı.",
    saveFailedTitle: "Bu değişiklik kaydedilemedi",
    saveFailedApplied:
      "Yappers yeniden başlayana kadar geçerli.",
    saveFailedUnchanged: "Hiçbir şey değişmedi.",
    saveFailedUnknown:
      "Ayarlar güncel olmayabilir. Kontrol etmek için bu sayfayı yeniden aç.",
  },
};
