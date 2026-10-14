import { commandErrorMessage } from "../../commandErrors";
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
  freshStartFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.freshStartFailed"),
  accountRequired: "Bu cihazın kurtarılması gerekiyor",
  accountDetail: "Yappers, bu cihazın geçerli durumundan normal hesap işlemlerini yetkilendiremiyor.",
  normalActionsBlocked:
    "Hesap hazır olduğunu bildirene kadar mesajlar, Space'ler ve cihaz değişiklikleri kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
  restoreAddBackup: "Yedek dosyası ekle",
  restoreBackupAdded: "Yedek dosyası eklendi. Geri yükleme bitince içe aktarımı Ayarlar, Gizlilik bölümünde tamamlayın.",
  restoreBackupFailed: (code: string) => commandErrorMessage("tr", code, "recovery.restoreBackupFailed"),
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
  startOverFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Posta kutusu kurtarması tamamlanmadı, yeniden deneniyor",
  mailboxRecoveryIncomplete: "Posta kutusu kurtarması tamamlanmadı",
  restoreReason: (reason: string | null): string => commandErrorMessage("tr", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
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
  wordsSaveFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Yappers kurtarma kelimeleri. Bu dosyayı güvende tut ve kimseyle paylaşma: bu kelimelere sahip olan herkes hesabını ele geçirebilir.",
};
