import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  startupSchemaTitle: "Bu sürüm verilerini açamıyor",
  startupStoreTitle: "Yerel veriler okunamadı",
  startupBackendTitle: "Yappers'ın hizmeti yanıt vermiyor",
  startupIoTitle: "Yappers veri klasörüne ulaşamıyor",
  startupIoDetail:
    "Diskte boş yer olduğunu ve klasörü antivirüs gibi başka bir programın engellemediğini kontrol et.",
  startupCorruptTitle: "Yerel verilerin bozuk",
  startupCorruptDetail:
    "Yeniden dene. Sorun sürerse sıfırdan başla ve hesabını kurtarma kelimelerinle geri yükle.",
  startupPairingTitle: "Cihaz eşleştirmesi sürdürülemedi",
  startupPairingDetail:
    "Yarım kalan bir cihaz eşleştirmesi okunamadı. Yeniden dene ya da günlükleri kaydet.",
  startupOpenTitle: "Yappers verilerini açamadı",
  startupOpenDetail:
    "Yeniden dene. Sorun sürerse sıfırdan başla ve hesabını kurtarma kelimelerinle geri yükle.",
  freshStart: "Verileri kenara taşı ve sıfırdan başla",
  freshStartTitle: "Veriler kenara taşınsın mı?",
  freshStartDetail:
    "Yappers veri klasörünü yeni bir adla saklar ve boş olarak yeniden başlar. Sonra hesabını kurtarma kelimelerinle geri yükle ya da bu cihazı yeniden eşleştir.",
  freshStartConfirm: "Taşı ve yeniden başlat",
  freshStartWord: "sıfırdan başla",
  freshStartTypePrompt: (word: string) => `Devam etmek için ${word} yaz.`,
  freshStartFailed: (code: string): string => {
    switch (code) {
      case "startup_fresh_start_failed":
        return "Veri klasörü taşınamadı. Onu kullanan programları kapatıp yeniden dene.";
      default:
        return "Sıfırdan başlamak şu anda kullanılamıyor.";
    }
  },
  accountRequired: "Bu cihazın kurtarılması gerekiyor",
  accountDetail: "Yappers, bu cihazın geçerli durumundan normal hesap işlemlerini yetkilendiremiyor.",
  normalActionsBlocked:
    "Hesap hazır olduğunu bildirene kadar mesajlar, Space'ler ve cihaz değişiklikleri kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
  restoreAddBackup: "Yedek dosyası ekle",
  restoreBackupAdded: "Yedek dosyası eklendi. Geri yükleme bitince içe aktarımı Ayarlar, Gizlilik bölümünde tamamlayın.",
  restoreBackupFailed: (code: string) => code === "account_import_owner_mismatch" ? "Bu yedek başka bir hesaba ait." : code === "account_import_file_changed" ? "Dosya okunurken değişti. Yeniden seçin." : code === "account_import_selection_changed" ? "Mevcut yedek değişti. En yeni kopyayı tutun ya da eski dosyayı yeniden seçip inceleyin." : code === "account_import_conflict" ? "Bu kopya aynı sürümdeki bir yedekle çelişiyor. Mevcut seçim korundu." : "Bu dosya eklenemedi.",
  restoreBackupNewestDefault: "Varsayılan olarak en yeni doğrulanmış yedek seçilir. Daha eski dosya için onayınız gerekir.",
  restoreBackupNewestKept: "Bu geri yükleme için en yeni doğrulanmış yedek korundu.",
  restoreBackupOlderTitle: "Bu eski yedek dosyası kullanılsın mı?",
  restoreBackupOlderDetail: "Daha yeni doğrulanmış bir yedek zaten mevcut. Bu eski kopya son profil, kişi veya Space değişikliklerini içermeyebilir. Bilinen daha yeni ayarlar korunur. Sonradan daha yeni bir kopya gelirse yine otomatik olarak o seçilir.",
  restoreBackupUseOlder: "Eski dosyayı kullan",
  restoreBackupKeepNewest: "En yeni yedeği tut",
  restoreBackupDateUnknown: "tarih bilinmiyor",
  restoreBackupFileDetail: (name: string, date: string) => `${name} — dosyanın değiştirilme tarihi: ${date}`,
  restoreBackupWarning: "Bu, verilerinize her zaman ulaşabileceğinizi garanti etmez. En iyi yedek, kendi kopyanızı saklamak (dışa aktarmak) veya hesabınızı başka bir cihazla eşitlemektir.",
  restoreTitle: "Hesabın geri yükleniyor…",
  restoreIncomplete: "Geri yükleme tamamlanamadı",
  restoreRetrying: "Otomatik olarak yeniden deneniyor.",
  restorePaused: "Geri yükleme duraklatıldı.",
  startOver: "Baştan başla",
  startOverHint: "Kurtarma kelimeleri yanlış olabilir; baştan başla ve yeniden gir.",
  startOverTitle: "Geri yükleme baştan başlasın mı?",
  startOverDetail:
    "Bu cihaz girdiğin kurtarma kelimelerini unutur. Hesabında hiçbir şey değişmez.",
  startOverFailed: (code: string): string => {
    switch (code) {
      case "account_exists":
        return "Bu geri yükleme cihazı zaten kurdu, baştan başlatılamaz.";
      default:
        return "Baştan başlatılamadı. Tekrar dene.";
    }
  },
  mailboxRecoveryRetrying: "Posta kutusu kurtarması tamamlanmadı, yeniden deneniyor",
  mailboxRecoveryIncomplete: "Posta kutusu kurtarması tamamlanmadı",
  restoreReason: (reason: string | null): string => {
    switch (reason) {
      case "mailbox_unavailable": return "Posta kutusuna ulaşılamıyor.";
      case "history_not_found": return "Hesabın geçmişi henüz bulunamadı.";
      case "unsupported": return "Posta kutusu henüz hesap geri yüklemeyi desteklemiyor.";
      case "invalid_history": return "Hesabın geçmişi doğrulanamadı.";
      case "discovery_unavailable": return "Diğer cihazlara veya güvenilen arkadaşlara henüz ulaşılamıyor.";
      case "activation_failed": return "Geri yüklenen hesap henüz etkinleştirilemedi.";
      default: return "Hesabın geçmişi kurtarılmaya devam ediyor.";
    }
  },
  wordsCopy: "Kopyala",
  wordsCopyLabel: "Kurtarma kelimelerini kopyala",
  wordsCopied: "Kopyalandı",
  wordsSave: "Kaydet",
  wordsSaveLabel: "Kurtarma kelimelerini dosyaya kaydet",
  wordsCopiedNote:
    "Kopyalandı. Kelimeler, sonra başka bir şey kopyalanmadıysa 60 saniye sonra panodan silinir. Pano geçmişi tutan bir araç yine de bir kopya saklayabilir.",
  wordsCopyFailed: "Kelimeler kopyalanamadı. Onları seçip kendin kopyala.",
  wordsSaved: (destination: string) =>
    `${destination} konumuna kaydedildi. Dosyayı çevrimdışı tut.`,
  wordsSaveFailed: (code: string): string => {
    switch (code) {
      case "save_file_busy":
        return "Bir kaydetme penceresi zaten açık. Önce onu bitir, sonra yeniden dene.";
      case "save_file_write_failed":
        return "Dosya yazılamadı. Kaydedebileceğin bir yer seç, örneğin Belgeler klasörü.";
      case "save_file_unavailable":
        return "Burada dosya kaydetme kullanılamıyor.";
      case "recovery_words_invalid":
        return "Bu kelimeler geçerli bir kurtarma ifadesi olmadığı için kaydedilemez.";
      default:
        return "Kelimeler kaydedilemedi. Yeniden dene.";
    }
  },
  wordsFileHeader:
    "Yappers kurtarma kelimeleri. Bu dosyayı güvende tut ve kimseyle paylaşma: bu kelimelere sahip olan herkes hesabını ele geçirebilir.",
};
