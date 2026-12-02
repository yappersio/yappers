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
  activity: {
    playing: (name: string) => `${name} oynuyor`,
    listening: (name: string) => `${name} dinliyor`,
    using: (name: string) => `${name} kullanıyor`,
  },
  activitySettings: {
    title: "Etkinlik durumu",
    description: "Yalnızca bu cihaz. Varsayılan olarak kapalı.",
    master: "Ne yaptığımı paylaş",
    masterDescription:
      "Çalışan oyunları ve uygulamaları birkaç saniyede bir küçük yerleşik listeyle eşleştir.",
    privacy:
      "Bu cihazdan yalnızca eşleşen uygulama adı, türü ve başlama zamanı çıkar. Süreç listen asla çıkmaz.",
    shareWith: "Şununla paylaş",
    everyone: "Varlığımı paylaştığım herkes",
    friends: "Yalnızca arkadaşlar",
    friendsDescription:
      "Yalnızca diğer güncel üyelerinin tamamı kabul edilmiş arkadaşların olan Space'ler.",
    spaces: "Seçili Space'ler",
    chooseSpaces: "Space seç",
    music: "Müziği göster",
    musicDescription:
      "Sistem medya oturumunu okur. macOS'ta herkese açık Şimdi Çalıyor API'si yok, bu yüzden orada müzik algılanmaz.",
    hidden: "Gizli uygulamalar",
    hiddenDescription: "Gizli bir uygulama çalışırken bile asla paylaşılmaz.",
    noHidden: "Gizli uygulama yok.",
    custom: "Uygulamaların",
    customDescription:
      "Katalogda olmayan bir uygulamayı çalıştırılabilir adıyla ekle.",
    customExecutable: "Çalıştırılabilir veya uygulama adı",
    customName: "Görünen ad",
    customKind: "Tür",
    customPlaying: "Oyun",
    customUsing: "Uygulama",
    addApp: "Uygulama ekle",
    removeApp: (name: string) => `${name} kaldır`,
    preview: "Canlı önizleme",
    previewDescription: "Diğer insanların şu anda gördüğü.",
    previewNothing: "Şu anda bir şey yok.",
    previewOff: "Etkinlik paylaşımı kapalı.",
    checkNow: "Şimdi denetle",
    lastChecked: (time: string) => `${time} denetlendi`,
    mobileUnavailable:
      "Algılama masaüstünde çalışır. Telefonlar başkalarının paylaştığını gösterebilir ve profilden elle durum ayarlayabilir.",
    invalidExecutable: "Çalıştırılabilir veya uygulama adını gir.",
    invalidName: "Görünen adı gir.",
    invalidTooLong: "Bu girdi çok uzun.",
    tooManyApps: "Başka bir uygulama eklemeden önce birini kaldır.",
    loadFailedTitle: "Bu ayarlar yüklenemedi",
    loadFailed: "Bu cihazın etkinlik ayarları okunamadı.",
    saveFailedTitle: "Bu değişiklik kaydedilmedi",
    saveFailed: "Etkinlik paylaşımı kapalı veya değişmemiş olabilir.",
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
