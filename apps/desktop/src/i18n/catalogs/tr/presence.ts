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
    groupTitle: "Çevrimiçi durum ve yazıyor göstergesi",
    groupDescription: "Yalnızca bu cihazda saklanır. Diğer cihazlarının kendi tercihi vardır.",
    shareStatus: "Çevrimiçi olduğumu göster",
    shareStatusDescription:
      "Space üyeleri bu cihazı çevrimiçi ve en son ne zaman görüldüğüyle birlikte görür. Kapalıyken çevrimdışı görürler ve son görülme zamanı kendilerine bildirilmez.",
    typingIndicators: "Yazıyor göstergesi",
    typingIndicatorsDescription:
      "Başkaları yazarken göster, sen yazarken onların görmesine izin ver. Kapalıyken bu cihaz yazma bilgisini ne gönderir ne gösterir.",
    hiddenNote:
      "Bu cihazın doğrudan bağlı olduğu üyeler, bağlı olduğunu yine de fark edebilir.",
    loadFailedTitle: "Çevrimiçi durum ayarları kullanılamıyor",
    loadFailed: "Bu cihazın çevrimiçi durum ayarları okunamadı.",
    saveFailedTitle: "Bu değişiklik kaydedilemedi",
    saveFailedApplied:
      "Yappers yeniden başlayana kadar geçerli; sonra bu cihaz kayıtlı tercihe döner.",
    saveFailedUnchanged: "Hiçbir şey değişmedi.",
    saveFailedUnknown:
      "Anahtarlar cihazın şu anki durumunu göstermiyor olabilir. Kontrol etmek için bu sayfayı yeniden aç.",
  },
};
