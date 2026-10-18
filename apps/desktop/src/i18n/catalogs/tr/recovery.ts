import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  startupSchemaTitle: "Bu sürüm verilerini açamıyor",
  startupStoreTitle: "Yerel veriler okunamadı",
  startupBackendTitle: "Yappers'ın hizmeti yanıt vermiyor",
  startupIoTitle: "Yappers veri klasörüne ulaşamıyor",
  startupIoDetail:
    "Diskte yer olduğunu ve antivirüs gibi bir programın klasörü engellemediğini kontrol et.",
  startupCorruptTitle: "Verilerin bozuk",
  startupCorruptDetail:
    "Tekrar dene. Sorun sürerse sıfırdan başla ve hesabını kurtarma kelimelerinle geri yükle.",
  startupPairingTitle: "Eşleştirmeye devam edilemedi",
  startupPairingDetail:
    "Yarım kalan eşleştirme okunamadı. Tekrar dene ya da günlükleri kaydet.",
  startupOpenTitle: "Yappers verilerini açamadı",
  startupOpenDetail:
    "Tekrar dene. Sorun sürerse sıfırdan başla ve hesabını kurtarma kelimelerinle geri yükle.",
  freshStart: "Verileri kenara taşı ve sıfırdan başla",
  freshStartTitle: "Veriler kenara taşınsın mı?",
  freshStartDetail:
    "Veri klasörü yeni bir adla saklanır ve Yappers boş açılır. Sonra hesabını kurtarma kelimelerinle geri yükle ya da cihazı yeniden eşleştir.",
  freshStartConfirm: "Taşı ve yeniden başlat",
  freshStartWord: "sıfırdan başla",
  freshStartTypePrompt: (word: string) => `Devam etmek için ${word} yaz.`,
  freshStartFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.freshStartFailed"),
  accountRequired: "Bu cihazın kurtarılması gerekiyor",
  accountDetail: "Bu cihazda hesap şu an kullanılamıyor.",
  normalActionsBlocked:
    "Hesap hazır olana kadar mesajlar, Space'ler ve cihaz ayarları kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
  restoreAddBackup: "Yedek dosyası ekle",
  restoreBackupAdded: "Yedek dosyası eklendi. Geri yükleme bitince Ayarlar > Gizlilik'ten içe aktarmayı tamamla.",
  restoreBackupFailed: (code: string) => commandErrorMessage("tr", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "En yeni doğrulanmış yedek seçilir. Daha eski bir dosya için onayın gerekir.",
  restoreBackupNewestKept: "Bu geri yükleme için en yeni doğrulanmış yedek korundu.",
  restoreBackupOlderTitle: "Bu eski yedek dosyası kullanılsın mı?",
  restoreBackupOlderDetail: "Daha yeni bir yedek zaten var. Bu eski kopyada son profil, kişi ya da Space değişiklikleri olmayabilir. Daha yeni ayarlar korunur; sonra daha yeni bir kopya gelirse o seçilir.",
  restoreBackupUseOlder: "Eski dosyayı kullan",
  restoreBackupKeepNewest: "En yeni yedeği tut",
  restoreBackupDateUnknown: "tarih bilinmiyor",
  restoreBackupFileDetail: (name: string, date: string) => `${name} · değiştirilme: ${date}`,
  restoreBackupWarning: "Bu yedeğin her zaman geri geleceği garanti değil. En güvenlisi hesabını başka bir cihazınla da eşleştirmek.",
  restoreTitle: "Hesabın geri yükleniyor…",
  restoreIncomplete: "Geri yükleme tamamlanamadı",
  restoreRetrying: "Otomatik olarak tekrar deneniyor.",
  restorePaused: "Geri yükleme duraklatıldı.",
  startOver: "Baştan başla",
  startOverHint: "Kelimeler yanlış olabilir; baştan başla ve yeniden gir.",
  startOverTitle: "Geri yükleme baştan başlasın mı?",
  startOverDetail:
    "Bu cihaz girdiğin kurtarma kelimelerini unutur. Hesabında hiçbir şey değişmez.",
  startOverFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Posta kutusundan geri yükleme bitmedi, tekrar deneniyor",
  mailboxRecoveryIncomplete: "Posta kutusundan geri yükleme bitmedi",
  restoreReason: (reason: string | null): string => commandErrorMessage("tr", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  wordsCopy: "Kopyala",
  wordsCopyLabel: "Kurtarma kelimelerini kopyala",
  wordsCopied: "Kopyalandı",
  wordsSave: "Kaydet",
  wordsSaveLabel: "Kurtarma kelimelerini dosyaya kaydet",
  wordsCopiedNote:
    "Kopyalandı. Başka bir şey kopyalamazsan 60 saniye sonra panodan silinir. Pano geçmişi tutan bir uygulama yine de saklayabilir.",
  wordsCopyFailed: "Kopyalanamadı. Kelimeleri seçip kendin kopyala.",
  wordsSaved: (destination: string) =>
    `${destination} konumuna kaydedildi. Dosyayı güvenli bir yerde tut.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Yappers kurtarma kelimeleri. Bu dosyayı güvende tut ve kimseyle paylaşma: bu kelimeleri bilen herkes hesabını ele geçirebilir.",
};
