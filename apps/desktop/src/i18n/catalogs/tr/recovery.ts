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
    "Antivirüs gibi bir programın klasörü engellemediğini kontrol et.",
  startupBusyTitle: "Başka bir program verilerini kullanıyor",
  startupBusyDetail:
    "Yappers’ın veri klasörünü açık tutan programı kapatıp tekrar dene. Hiçbir şey değişmedi.",
  startupDiskFullTitle: "Disk dolu",
  startupDiskFullDetail: "Biraz yer açıp tekrar dene. Hiçbir şey değişmedi.",
  startupCorruptTitle: "Verilerin bozuk",
  startupCorruptDetail: "Tekrar dene. Sürerse verilerini kurtar.",
  startupPairingTitle: "Eşleştirmeye devam edilemedi",
  startupPairingDetail:
    "Yarım kalan eşleştirme okunamadı. Tekrar dene ya da günlükleri kaydet.",
  startupOpenTitle: "Yappers verilerini açamadı",
  startupOpenDetail: "Tekrar dene. Sürerse verilerini kurtar.",
  startupKeystoreTitle: "Anahtarlığını aç",
  startupKeystoreDetail:
    "Sistem anahtarlığı reddettiği ya da kullanılamadığı için Yappers cihaz anahtarını okuyamıyor. Anahtarlığı aç (Android'de keystore kurulumunu tamamla), sonra tekrar dene.",
  startupKeystorePersistentTitle: "Anahtarlığın reddetmeye devam ediyor",
  startupKeystorePersistentDetail:
    "Anahtarlık birkaç kez reddetti; Yappers cihaz anahtarını okuyamıyor. Açıp tekrar dene. Sıfırdan başlarsan eski verilerin kenarda kalır.",
  startupNewerAppTitle: "Önce Yappers'ı güncelle",
  startupNewerAppDetail: "Bu verileri daha yeni bir Yappers yazdı. Açmak için uygulamayı güncelle.",
  startupWipeTitle: "Önce temizliği bitir",
  startupWipeDetail:
    "Yarım kalan silme bitmeden hiçbir şey açılmaz. Devam etmek için tekrar dene.",
  startupFreshUnavailableTitle: "Sıfırdan başlatılamıyor",
  startupFreshUnavailableDetail:
    "Bu hata bu ekrandan kenara taşınamıyor. Tekrar dene ya da Yappers'ı güncelle.",
  startupFreshFailedTitle: "Verilerin taşınamadı",
  startupFreshFailedDetail:
    "Veri klasörü kenara taşınamadı; hiçbir şey değişmedi. Klasörü kullanan uygulamaları kapatıp tekrar dene.",
  recoverData: "Verileri kurtar",
  recoverDataDetail:
    "Bozuk verileri kenara alır, temiz başlar ve okunabilenleri geri getiririz. Hiçbir şey silinmez.",
  recoverNewerConfirmTitle: "Daha yeni sürümün verileri kurtarılsın mı?",
  recoverNewerConfirmDetail:
    "Bu veriler daha yeni bir Yappers tarafından yazıldı. Kurtarma verileri kenara taşır; hiçbir şey silinmez. Bu sürüm yalnızca okuyabildiklerini geri getirir. Uygulamayı güncellemek daha iyi bir seçim.",
  recoverNewerConfirm: "Kenara taşı ve kurtar",
  recoverDataFailed: (code: string): string =>
    commandErrorMessage("tr", code, "recovery.recoverDataFailed"),
  exportData: "Verilerimi dışa aktar",
  exportDataHint: "Diskin bozuluyor olabilir. Önce verilerini başka bir sürücüye ya da USB belleğe kopyala, sonra tekrar dene.",
  exportDataDone: (destination: string) => `${destination} konumuna kopyalandı.`,
  exportDataPartial: (destination: string, failed: number) => `${destination} konumuna kopyalandı. ${failed} dosya okunamadı ve dışarıda kaldı.`,
  exportDataFailed: (code: string): string =>
    commandErrorMessage("tr", code, "recovery.exportDataFailed"),
  freshStart: "Sıfırdan başla",
  freshStartTitle: "Veriler kenara taşınsın mı?",
  freshStartDetail:
    "Eski verilerin kenarda saklanır ve Yappers boş açılır.",
  freshStartConfirm: "Taşı ve başlat",
  freshStartWarningContinue: "Devam et",
  freshStartNewerWarningTitle: "Yine de sıfırdan başlansın mı?",
  freshStartNewerWarningDetail:
    "Mümkünse önce Yappers'ı güncelle. Sıfırdan başlamak bu verileri kenara taşır; hiçbir şey silinmez.",
  freshStartKeystoreWarningTitle: "Anahtarlık olmadan sıfırdan başlansın mı?",
  freshStartKeystoreWarningDetail:
    "Anahtarlık birkaç kez reddetti. Sıfırdan başlamak eski verilerini kenarda tutar.",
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
  restoreBackupAdded: "Yedek eklendi. Hesabınla birlikte geri gelir; başka bir şey yapman gerekmez.",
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
  restoreTitle: "Hesabın geri getiriliyor",
  restorePhasePending: "Cihazların aranıyor",
  restorePhaseFetching: "Mesajların ve Space'lerin geri getiriliyor",
  restorePhaseAuthorizing: "Bu cihaz yetkilendiriliyor",
  restoreStartingEmpty: "Hesabın boş başlatılıyor",
  restorePhaseActivating: "Hesabın tamamlanıyor",
  restoreWaitingForFriend: "Hesabın gelince arkadaşına sorulacak",
  restoreIncomplete: "Geri yükleme tamamlanamadı",
  restoreRetrying: "Otomatik olarak tekrar deneniyor.",
  restorePaused: "Geri yükleme duraklatıldı.",
  startOver: "Baştan başla",
  startOverHint: "Kelimeler yanlış olabilir; baştan başla ve yeniden gir.",
  startOverTitle: "Baştan başlansın mı?",
  startOverDetail:
    "Bu cihaz girdiğin kurtarma kelimelerini unutur. Hesabında hiçbir şey değişmez.",
  startOverFailed: (code: string): string => commandErrorMessage("tr", code, "recovery.startOverFailed"),
  mailboxRecoveryRetrying: "Bazı veriler hâlâ geliyor. Yeniden deneniyor.",
  mailboxRecoveryIncomplete: "Bazı veriler hâlâ geliyor",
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
