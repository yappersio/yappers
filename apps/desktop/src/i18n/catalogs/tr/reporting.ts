export const reportingMessages = {
  report: "Şikayet et", reportSpace: "Space'i şikayet et", reports: "Şikayetler", received: "Şikayet alındı", help: "Moderatörlerin incelemesine yardımcı ol",
  reasons: ["İstenmeyen içerik", "Taciz veya nefret", "Tehdit veya şiddet", "Cinsel içerik", "Çocuk güvenliği", "Kimliğe bürünme", "Diğer"],
  reason: "Neden", note: "Not (isteğe bağlı)", include: "Şikayet edilen mesajları ekle", block: "Bu kişiyi ayrıca engelle",
  email: "Yappers ekibine de gönder (abuse@yappers.io)",
  consent: "Şikayet kimliği, neden, not, hesap/Space/mesaj kimlikleri, Space adı ve mesaj zamanları paylaşılır. Mesaj metinleri paylaşılmaz.",
  consentIncluded: "Şikayet kimliği, neden, not, hesap/Space/mesaj kimlikleri, Space adı ve mesaj zamanları ile önizlemedeki mesaj metinleri paylaşılır.",
  ownMail: "E-posta kendi e-posta hesabından gönderilir.", destination: (name: string) => `${name} moderatörlerine`, privateDestination: "Engellemeyi veya Yappers ekibine e-posta taslağını seç.",
  sent: "Şikayet moderatörlere ulaştı", pending: "Kaydedildi; bir moderatör bekleniyor", blocked: "Kişi engellendi", draft: "E-posta taslağını aç", copy: "Şikayeti kopyala", copied: "Şikayet kopyalandı", copyFailed: "Şikayet kopyalanamadı",
  composeFailed: "E-posta uygulamandan göndermek için Şikayeti kopyala seçeneğini kullan.", dismiss: "İncelemeye gerek yok", resolve: "Çözüldü olarak işaretle", resolved: "Çözüldü", dismissed: "İncelendi", open: "Bekliyor", empty: "Şikayet yok", more: "Daha fazla yükle", refresh: "Yenile", error: "İşlem tamamlanamadı. Tekrar dene.",
  matches: "Mesajla eşleşiyor", differs: "Mesajdan farklı", notCheckable: "Kontrol edilemiyor", truncated: "Kısaltıldı", id: "Şikayet kimliği", about: "Kötüye kullanım: abuse@yappers.io",
  messageDeleted: "Mesaj silindi",
} as const;
