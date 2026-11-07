import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

export const recoveryMessages: MessageCatalog["recovery"] = {
  showWords: "Kurtarma kelimelerini göster",
  showWordsWarning: "Bu kelimeleri gören hesabını ele geçirebilir. Kimsenin görmediğinden emin ol, ekran görüntüsü alma.",
  showWordsDone: "Bitti",
  showWordsWrongPassword: "Parola yanlış. Tekrar dene.",
  showWordsWait: "Parolanı tekrar denemeden önce biraz bekle.",
  showWordsUnavailable: "Kurtarma kelimeleri yönetici cihazlarında durur.",
  showWordsFailed: "Kurtarma kelimeleri gösterilemedi. Tekrar dene.",
  startupSchemaTitle: "Desteklenmeyen veri sürümü",
  startupStoreTitle: "Yerel veriler okunamadı",
  startupBackendTitle: "Yappers yanıt vermiyor",
  startupIoTitle: "Veri klasörüne ulaşılamıyor",
  startupIoDetail:
    "Diskte yer olduğunu ve antivirüs gibi bir programın klasörü engellemediğini kontrol et.",
  startupCorruptTitle: "Verilerin bozuk",
  startupCorruptDetail:
    "Tekrar dene. Sürerse sıfırdan başla ve kurtarma kelimelerini kullan.",
  startupPairingTitle: "Eşleştirmeye devam edilemedi",
  startupPairingDetail:
    "Yarım kalan eşleştirme okunamadı. Tekrar dene ya da günlükleri kaydet.",
  startupOpenTitle: "Yappers verilerini açamadı",
  startupOpenDetail:
    "Tekrar dene. Sürerse sıfırdan başla ve kurtarma kelimelerini kullan.",
  freshStart: "Sıfırdan başla",
  freshStartTitle: "Veriler kenara taşınsın mı?",
  freshStartDetail:
    "Eski verilerin kenarda saklanır ve Yappers boş açılır.",
  freshStartConfirm: "Taşı ve başlat",
  freshStartWord: "sıfırdan başla",
  freshStartTypePrompt: (word: string) => `Devam etmek için ${word} yaz.`,
  freshStartFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.freshStartFailed"),
  accountRequired: "Bu cihaz kurtarılmalı",
  accountDetail: "Bu cihazda hesap şu an kullanılamıyor.",
  normalActionsBlocked:
    "O zamana kadar mesajlar, Space'ler ve cihazlar kullanılamaz.",
  refresh: "Yenile",
  refreshFailed: "Hesap durumu yenilenemedi.",
  restoreAddBackup: "Yedek dosyası ekle",
  restoreBackupAdded: "Yedek eklendi. Geri yükleme bitince Ayarlar > Gizlilik'ten tamamla.",
  restoreBackupFailed: (code: string) => commandErrorMessage("tr", code, "recovery.restoreBackupFailed"),
  restoreBackupNewestDefault: "En yeni yedek kullanılır. Eski dosyalar için onayın gerekir.",
  restoreBackupNewestKept: "Bu geri yükleme için en yeni doğrulanmış yedek korundu.",
  restoreBackupOlderTitle: "Eski yedek kullanılsın mı?",
  restoreBackupOlderDetail: "Daha yeni bir yedek var. Bu, son değişiklikleri içermeyebilir.",
  restoreBackupUseOlder: "Eski dosyayı kullan",
  restoreBackupKeepNewest: "En yeni yedeği tut",
  restoreBackupDateUnknown: "tarih bilinmiyor",
  restoreBackupFileDetail: (name: string, date: string) => `${name} · değiştirilme: ${date}`,
  restoreBackupWarning: "Garanti değil. Güvende olmak için dışa aktar ya da başka cihaz eşleştir.",
  restoreTitle: "Hesabın geri yükleniyor…",
  restoreIncomplete: "Geri yükleme tamamlanamadı",
  restoreRetrying: "Otomatik olarak tekrar deneniyor.",
  restorePaused: "Geri yükleme duraklatıldı.",
  startOver: "Baştan başla",
  startOverHint: "Kelimeler yanlış olabilir; baştan başla ve yeniden gir.",
  startOverTitle: "Baştan başlansın mı?",
  startOverDetail:
    "Bu cihaz girdiğin kurtarma kelimelerini unutur. Hesabında hiçbir şey değişmez.",
  startOverFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Posta kutusu deneniyor",
  mailboxRecoveryIncomplete: "Posta kutusu eksik",
  restoreReason: (reason: string | null): string => commandErrorMessage("tr", reason === null ? "account_restore_pending" : "account_restore_" + reason, "recovery.restoreReason"),
  wordsCopy: "Kopyala",
  wordsCopyLabel: "Kurtarma kelimelerini kopyala",
  wordsCopied: "Kopyalandı",
  wordsSave: "Kaydet",
  wordsSaveLabel: "Kurtarma kelimelerini dosyaya kaydet",
  wordsCopiedNote:
    "Kopyalandı. 60 saniye sonra panodan silinir; pano geçmişi saklayabilir.",
  wordsCopyFailed: "Kopyalanamadı. Kelimeleri seçip kendin kopyala.",
  wordsSaved: (destination: string) =>
    `${destination} konumuna kaydedildi. Dosyayı güvenli bir yerde tut.`,
  wordsSaveFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.wordsSaveFailed"),
  wordsFileHeader:
    "Yappers kurtarma kelimeleri. Bu dosyayı güvende tut ve kimseyle paylaşma: bu kelimeleri bilen herkes hesabını ele geçirebilir.",
};
