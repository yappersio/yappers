// Bir Space'in AutoMod kuralları (2026-11-27): kelime filtresinin yanında bağlantı filtresi, anma
// sınırı ve spam eşikleri. Her üyenin uygulaması aynı imzalı kuralı uygular; değiştirilmiş bir
// uygulama tutulanları yine okuyabilir.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Bağlantıları, toplu anmaları ve spam'i tutun veya engelleyin.",
    honesty: "AutoMod her üyenin cihazında çalışır. Değiştirilmiş bir uygulama tutulanları yine okuyabilir.",
    loading: "AutoMod yükleniyor",
    loadFailedTitle: "AutoMod yüklenemedi",
    noPermission: "AutoMod'u değiştirmek için Mesajları denetle izni gerekir.",

    linkTitle: "Bağlantılar",
    linkLead: "Bir mesajın hangi bağlantıları taşıyabileceğini seçin.",
    linkModeLabel: "Bağlantı kuralı",
    modes: {
      off: "Kapalı",
      blockAll: "Tüm bağlantıları engelle",
      allow: "Yalnızca listelenen alan adlarına izin ver",
      block: "Listelenen alan adlarını engelle",
    },
    linkActionLabel: "Bağlantı kuralı çiğnendiğinde",
    actions: {
      hold: "İnceleme için tut",
      block: "Engelle",
    },
    domainsLabel: "İzin verilen veya engellenen alan adları",
    domainsHint: "example.com alt alan adlarını da kapsar. En çok 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Alan adı ekle",
    removeDomain: (domain: string): string => `${domain} alan adını kaldır`,
    noDomains: "Listelenen alan adı yok.",
    domainProblem: "Yol içeren bir bağlantı değil, alan adı yazın.",
    linkExemptRoleLabel: "Bağlantı muafiyeti",
    linkExemptRoleHint: "Bu roldeki üyeler bağlantıları serbestçe paylaşabilir.",
    noRole: "Rol yok",

    mentionTitle: "Anmalar",
    mentionLead: "Bir mesajın kaç kişiyi veya rolü anabileceğini sınırlayın.",
    mentionLimitLabel: "En çok anma",
    mentionLimitHint: "0 kuralı kapatır. Sınırın üstü Mesajları denetle izni ister.",
    mentionLimitUnit: "anma",

    repeatTitle: "Tekrarlanan metin",
    repeatLead: "Aynı metnin tekrar tekrar gönderilmesini tutun.",
    repeatCountLabel: "Kopya",
    repeatCountHint: "Üçüncü kopya ve sonrası inceleme bekler.",
    repeatWindowLabel: "Şu süre içinde",
    repeatWindowUnit: "saniye",

    rateTitle: "Mesaj hızı",
    rateLead: "Bir üyenin hızın üstündeki mesajlarını tutun.",
    rateCountLabel: "10 saniyedeki mesaj",
    rateCountHint: "Bunun üstündeki mesajlar inceleme bekler.",

    exemptTitle: "Muafiyetler",
    exemptLead: "Sahip ve Yöneticiler her zaman muaftır. Rolleri burada ekleyin.",
    exemptRolesLabel: "Muaf roller",
    exemptRolesHint: "En çok sekiz rol.",
    noExemptRoles: "Ek rol yok.",

    save: "AutoMod'u kaydet",
    revert: "Değişiklikleri geri al",
    saved: "AutoMod kaydedildi.",
    nothingChanged: "Hiçbir şey değişmedi.",
    saveFailed: "AutoMod kaydedilemedi.",
    changedElsewhereTitle: "AutoMod başka yerde değişti",
    changedElsewhere: "Başka bir denetçi değişiklikleri kaydetti. Görmek için yeniden yükleyin; sizinkiler kaybolur.",
    reload: "Yeniden yükle",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${max} alan adının ${domains} tanesi. ${maxRoles} muaf rolün ${roles} tanesi.`,
  },
} as const;
