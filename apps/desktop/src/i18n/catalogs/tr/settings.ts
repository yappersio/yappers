import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const settingsMessages: MessageCatalog["settings"] = {
  exportLogs: "Günlükleri dışa aktar",
  exportLogsDescription: "Sorunları incelemek için son uygulama günlükleri.",
  exportLogsAction: "ZIP kaydet",
  logsExported: "Günlükler dışa aktarıldı.",
  blockedPeople: "Engellenen kişiler",
  tabGeneral: "Genel",
  tabPreviews: "Önizlemeler",
  tabLockBackup: "Kilit ve yedek",
  tabLooks: "Görünümler",
  tabSharing: "Paylaşım",
  tabData: "Veri",
  tabAlerts: "Uyarılar",
  tabSounds: "Sesler",
  tabServer: "Sunucun",
  tabLicences: "Lisanslar",
  tabLimits: "Sınırlar",
  pokes: {
    title: "Dürtmeler",
    description: "İkiniz de çevrimiçiyken arkadaşlar arasında küçük bir dürtme.",
    toggle: "Dürtme al",
    toggleDescription:
      "Arkadaşların ikiniz de çevrimiçiyken seni dürtebilir. Varsayılan olarak kapalı.",
    selfOffHint: "Aynı seçeneği açan arkadaşları dürtmek için aç.",
    failedTitle: "Kaydedilemedi.",
    failed: "Seçim değişmedi. Tekrar dene.",
  },
  downloadsTitle: "İndirilenler",
  downloadsDm: "Özel mesaj",
  downloadsRefresh: "Yenile",
  downloadsEmpty: "Bu cihazda henüz dosya yok.",
  downloadsPartial: "Bazı sohbetler okunamadı. Tekrar denemek için yenile.",
  downloadsSentByYou: "Sen gönderdin",
  downloadsRemove: "Kaldır",
  downloadsRemoveTitle: "Bu cihazdan kaldırılsın mı?",
  downloadsConfirm: "Başkaları artık onu senden indiremez.",
  downloadsChanged: "Dosya veya oturumun değişti. Yenileyip tekrar dene.",
  downloadsRemoved: "Dosya bu cihazdan kaldırıldı.",
  downloadsRemoveAll: "Tümünü kaldır",
  downloadsRemoveAllTitle: "Tüm dosyalar bu cihazdan kaldırılsın mı?",
  downloadsRemoveAllConfirm: "Gönderdiklerin kalır. Diğerlerini başkaları artık senden indiremez.",
  downloadsRemovedAll: (removed: number, kept: number): string =>
    kept > 0 ? `${removed} dosya kaldırıldı, kullanımdaki ${kept} kaldı.` : `${removed} dosya kaldırıldı.`,
  cacheTitle: "Önbellek",
  cacheEmpty: "Temizlenecek bir şey yok.",
  cacheClear: "Önbelleği temizle",
  cacheConfirmTitle: "Önbellek temizlensin mi?",
  cacheConfirm: (size: string): string =>
    `Başkalarının Space dosyalarından ${size} bu cihazdan kaldırılır. Özel mesaj dosyaların ve kendi yüklemelerin kalır.`,
  cacheCleared: (size: string, kept: number): string =>
    kept > 0 ? `${size} boşaldı, kullanımdaki ${kept} kaldı.` : `${size} boşaldı.`,
  cacheKeptReasons: (reasons: { otherOwner: number; mirrored: number; failed: number }): string =>
    `Kalanlar: ${[reasons.otherOwner > 0 ? `${reasons.otherOwner} başka bir sahipte` : "", reasons.mirrored > 0 ? `${reasons.mirrored} yansıtılan bir Space'te` : "", reasons.failed > 0 ? `${reasons.failed} silinemedi` : ""].filter((part) => part !== "").join(", ")}.`,
  downloadsError: (code: string) =>
    code === "download_held"
      ? "Dosya şu an kullanımda. Sonra tekrar dene."
      : code === "download_sent_by_you"
        ? "Senin gönderdiğin dosyalar bu cihazda tutulur."
        : code === "download_changed"
          ? "Dosya veya oturumun değişti. Yenileyip tekrar dene."
          : "Dosya işlemi tamamlanamadı. Yenileyip tekrar dene.",
  accountBackupImport: "Yedeği içe aktar",
  accountBackupImporting: "İçe aktarılıyor…",
  accountBackupImportConfirmTitle: "Yedek içe aktarılsın mı?",
  accountBackupImportConfirm:
    "Arkadaşlar, Space'ler, engeller ve profil birleşir. Ayarlar yedekten gelir.",
  accountBackupImportConfirmLabel: "Dosya seç",
  accountBackupImported: (contacts: number, spaces: number, blocks: number, waiting: number, failed: number) =>
    `Yedek içe aktarıldı: ${contacts} arkadaş geri yüklendi, ${waiting} arkadaş bekleniyor, ${failed} doğrulanamadı; ${spaces} Space, ${blocks} engel.`,
  accountBackupImportLeft: "Bazı öğeler arkadaşların ya da cihazların eşitlendikçe görünür.",
  accountBackupImportOlder: "Bu kopya en yeni yedeğinden eski; ayarların korundu.",
  accountBackupSettingsSkipped: "Bazı ayarlar uygulanamadı. Ayarlar'dan yeniden ayarla.",
  accountBackupImportRestart: "Uygula ve yeniden başlat",
  accountBackupImportFailed: (code: string) =>
    commandErrorMessage("tr", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Bir yedeğin içe aktarılması bekleniyor.",
  accountBackupFinishImport: "İçe aktarmayı bitir",
  accountBackupDiscardSkipped: "Önceki yedek ve içindeki mesajlar hâlâ bekliyor. Bunları korumak için içe aktarmayı tamamla veya kayıtlı kopyayı silip yeni dosyayı içe aktar.",
  accountBackupReplaceSkipped: "Sil ve yeni dosyayı içe aktar",
  accountBackupPartialHistory: (entries: number, imported: number, refused: number) =>
    `Mesaj geçmişi eksik. ${entries} kayıt incelendi, ${imported} kayıt eklendi ve ${refused} kayıt atlandı. İçe aktarmayı yeniden deneyebilirsin.`,
  accountBackupDiscardHistory: "Bekleyen kopyayı sil",
  accountBackupDiscardHistoryWarning: "Kayıtlı yedek ve henüz içe aktarılmamış mesajlar silinecek. Geri yüklenmiş mesajlar korunacak.",
  accountBackupFriendsToggle: "Arkadaşlarla yedekleşme",
  accountBackupFriendsOffTitle: "Yedekleşme kapatılsın mı?",
  accountBackupFriendsOffDescription:
    "Kapatınca bu cihazda yedek paylaşımı durur. İptal isteğini imzaladığında arkadaşının yedeği ve doğrulama kayıtları bu cihazdan silinir. İsteğin ulaştığı ve uzaktaki kopyaların silindiği doğrulanamaz.",
  accountBackupWarnings: {
    importUnavailable: "Bekleyen yedek içe aktarma işlemi okunamadı. Yedekleme ayarlarını yine de değiştirebilirsin.",
    more: "Daha fazla arkadaş göster",
    unsigned: "Bazı iptal istekleri hâlâ imzanı bekliyor.",
    unconfirmed: "İptal istekleri imzalandı. Teslim edildikleri ve uzaktaki kopyaların silindiği doğrulanmadı.",
    partial: "Kısmi yedek kaydedildi. Bazı kayıtlar eksik. Önceki yedeğini sakla.",
    partialUnconfirmed: "Bazı kayıtlar eksik ve yedeğin kaydedildiği doğrulanamadı. Önceki yedeğini sakla.",
  },
  accountBackupFriendsOffConfirm: "Kapat",
  accountBackupBuddiesTitle: "Güvenilir arkadaşlar",
  accountBackupBuddiesDescription:
    "Güvenilir arkadaşlarınla şifreli yedeklerinizi karşılıklı saklarsınız.",
  accountBackupHeldTotal: (friends: number, size: string) =>
    `${friends} arkadaşın yedeğini saklıyorsun (${size}).`,
  accountBackupWaitingUnlock: "Hesap anahtarın kilitli. “Şimdi yedekle” seçeneğine dokun ve istenirse uygulama parolanı gir.",
  accountBackupFinishPrompt: "Bir yedeğin içe aktarılması tamamlanmayı bekliyor.",
  accountBackupNoFriends: "Yedekleşmek için önce arkadaş ekle.",
  accountBackupBuddyVerified: (ago: string) => `Seni koruyor, doğrulandı: ${ago}`,
  accountBackupBuddyVerifiedNow: "Seni koruyor, az önce doğrulandı",
  accountBackupBuddyMutual: (name: string) => `${name} yedeğini saklayacak; henüz denetlenmedi`,
  accountBackupBuddyWaiting: (name: string) => `${name} seni de güvenilir arkadaş olarak eklemeli`,
  accountBackupBuddyTrustsYou: (name: string) => `${name} seninle güvenilir arkadaş olmak istiyor`,
  accountBackupBuddyHolding: (size: string) => `Onun yedeğini saklıyorsun (${size})`,
  accountBackupBuddyFailed: (code: string) =>
    commandErrorMessage("tr", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Şimdi yedekle",
  accountBackupBackingUp: "Yedekleniyor…",
  accountBackupLast: (when: string) => `Son yedek ${when}`,
  accountBackupNone: "Arkadaşlarında henüz yedeğin yok.",
  accountBackupJustNow: "az önce",
  accountBackupUnverified: "Hiçbir güvenilir arkadaş 14 gündür yedeğini doğrulamadı.",
  accountBackupTitle: "Hesap yedeği",
  accountBackupWarning: "Garanti değil. Güvende olmak için dışa aktar ya da başka cihaz eşleştir.",
  accountBackupPassword: "Uygulama parolası",
  accountBackupPasswordTitle: "Uygulama parolası",
  accountBackupPasswordReason: "Hesabının yedeğini korumak için.",
  accountBackupPasswordContinue: "Devam et",
  accountBackupRevealPassword: "Parolayı göster",
  accountBackupExport: "Yedeği dışa aktar",
  accountBackupSaving: "Dışa aktarılıyor…",
  accountBackupSaved: (destination: string) => `Hesap yedeği kaydedildi: ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) =>
    `Yedek kaydedildi: ${destination}; ama kayıt doğrulanamadı.`,
  accountBackupFailed: (code: string) =>
    commandErrorMessage("tr", code, "settings.accountBackupFailed"),

  routeTitle: "Ayarlar",
  autoDownloadTitle: "Otomatik indirme",
  autoDownloadPhotos: "Fotoğraflar",
  autoDownloadEveryone: "Herkesten",
  autoDownloadTrusted: "Arkadaşlar ve Space'lerim",
  autoDownloadWifi: "Yalnızca Wi-Fi'da",
  autoDownloadNever: "Hiçbir zaman",
  autoDownloadOtherFiles: "Videolar ve dosyalar",
  autoDownloadOnTap: "Dokununca",
  mobileDataStorage: "Veri ve depolama",
  changeSection: "Ayarlar bölümünü değiştir",
  groupAccount: "Hesap",
  groupExperience: "Deneyim",
  groupNetwork: "Ağ",
  groupSystem: "Sistem",
  sectionProfile: "Profil",
  sectionAccounts: "Hesaplar",
  sectionAppearance: "Görünüm",
  sectionLanguage: "Dil",
  sectionChat: "Sohbet",
  sectionPrivacy: "Gizlilik",
  sectionActivity: "Etkinlik",
  sectionContribution: "Dosya paylaşımı",
  sectionStorage: "Depolama",
  sectionNetwork: "Aktarma sunucuları",
  sectionDevices: "Cihazlar",
  sectionDiagnostics: "Tanılama",
  sectionAbout: "Hakkında",
  sectionHelp: "Yardım",
  sectionWorkspaces: "Kanvas",
  sectionVoice: "Ses",
  sectionStickers: "Çıkartmalar",
  sectionBots: "Botlar",
  chatTitle: "Sohbet",
  languageSectionTitle: "Dil",
  languagePickerLabel: "Uygulama dili",
  languageSystem: (resolved: string): string => `Sistem varsayılanı (${resolved})`,
  languageNames: {
    en: "İngilizce",
    tr: "Türkçe",
    de: "Almanca",
    es: "İspanyolca",
    fr: "Fransızca",
    "pt-BR": "Portekizce (Brezilya)",
  },
  languageNativeNames: {
    en: "English",
    tr: "Türkçe",
    de: "Deutsch",
    es: "Español",
    fr: "Français",
    "pt-BR": "Português (Brasil)",
  },
  profileTitle: "Profil",

  profileAccountId: "Hesap kimliğin",
  profileAccountIdCopy: "Hesap kimliğini kopyala",
  profileAccountIdCopied: "Hesap kimliği kopyalandı",
  profileAccountIdCopyFailed: "Kopyalanamadı. Kimliği seçip kopyala.",
  profileBanner: "Kapak",
  profileSaved: "Profil bu cihaza kaydedildi.",
  profileSavedOffline: "Tekrar çevrimiçi olunca paylaşılır.",
  profileRefreshPending: "Profilin kaydedilmiş olabilir. En güncel hâli gösteriliyor.",
  profileRefreshFailed: "Profilin kaydedilmiş olabilir ama yenilenemedi.",
  profileStale: "Sen düzenlerken profil değişti. Kaydetmeden önce taslağı sıfırla.",
  resetDraft: "Taslağı sıfırla",
  unsavedChanges: "Kaydedilmemiş değişiklikler",
  discardChanges: "Vazgeç",
  statusNotPresence: "Arkadaşların görür; çevrimiçi olduğunu göstermez.",
  appearanceTitle: "Görünüm",
  renderingTitle: "Görüntüleme",
  material: "Yüzey",
  materialGlass: "Cam",
  materialTinted: "Renkli",
  materialSolid: "Düz",

  motion: "Hareket",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  portals: "Geçiş efektleri",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",
  playPreview: "Oynat",
  portalPreviewLabel: "Geçiş önizlemesi",
  ambientEffects: "Ortam efektleri",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",

  density: "Yoğunluk",
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
  appIconMatch: "Uygulama simgesi görünüme uysun",
  appIconMatchDescription: "Ana ekran simgesi etkin görünümü izler.",
  relayLabels: "Sekme yazıları",

  homePlace: "Ana sayfa arka planı",

  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Vazgeç",
  previewBarLabel: "Önizleme",
  previewNote: "Önizliyorsun. Korumazsan sayfadan çıkınca geri alınır.",
  resetAppearance: "Görünümü sıfırla",
  resetAppearanceConfirmTitle: "Görünüm sıfırlansın mı?",
  resetAppearanceConfirmBody: "Bu cihazdaki tüm görünüm ayarları varsayılana döner.",
  resetAppearanceConfirmAction: "Sıfırla",
  appearanceSaveError: "Görünüm bu cihazda kaydedilemedi.",
  privacyTitle: "Kimlik ve gizlilik",
  receiptsTitle: "Okundu bilgileri",
  receiptsDescription: "Kişilerinin neleri aldığını ve okuduğunu nasıl bildiği.",
  readReceipts: "Okundu bilgisi",
  readReceiptsDescription:
    "Mesajları okuduğunda göster. Kapalıyken okundu bilgisi göndermez ve görmezsin.",
  receiptsLoadFailed: "Bu ayar yüklenemedi.",
  receiptsSaveFailed: "Bu değişiklik kaydedilmedi. Tekrar dene.",

  contributionTitle: "Dosya paylaşımı",
  contributionDescription: "Bu cihaz başkalarının dosyalarından ne kadar tutsun ve paylaşsın.",
  contributionSaved: "Dosya paylaşımı ayarları kaydedildi.",
  contributionRefreshPending: "Ayarlar kaydedilmiş olabilir. Güncel değerler gösteriliyor.",
  voiceTitle: "Ses",

  voiceKeyboardTitle: "Klavye",
  aboutTitle: "Hakkında ve tanılama",
  quitTitle: "Çıkış",
  quitHint: "Pencereyi kapatınca Yappers mesaj ve aramalar için çalışmaya devam eder.",
  quitAction: "Yappers'tan çık",
  windowsStartupTitle: "Başlangıç",
  startWithWindows: "Windows ile başlat",
  windowsStartupFailed: "Başlangıç ayarı okunamadı ya da değiştirilemedi. Tekrar dene.",
  schemaVersion: "Veri biçimi sürümü",
  supportedSchemaVersion: "Desteklenen en yeni biçim",
  storeOpen: "Yerel veriler açık",
  contentDegraded: "Dosya deposunda sorun var",
  coarseNetwork: "Ağ",
  fontsTitle: "Yazı tipleri",
  fontLicensesTrigger: "Yazı tipi lisansları (OFL)",
  iconsTitle: "Simgeler",
  iconsCredit: (authors: string, site: string, license: string) =>
    `Simgeler: ${authors}. Kaynak: ${site} (${license})`,
  iconLicenseTrigger: "Simge lisansı (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit:
    "Twemoji \u00e7izimleri Twitter ve katk\u0131da bulunanlara aittir; jdecked/twemoji " +
    "taraf\u0131ndan s\u00fcrd\u00fcr\u00fcl\u00fcr ve Creative Commons At\u0131f 4.0 (CC " +
    "BY 4.0) ile sunulur. Kaynak: github.com/jdecked/twemoji. Lisans: " +
    "creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit:
    "Emoji verileri Emojibase (MIT), a\u00e7\u0131klamalar Unicode CLDR (Unicode License " +
    "v3) kaynakl\u0131d\u0131r. \u00c7izimler ve veriler uygulamada yerel olarak bulunur.",
  emojiLicenseTrigger: "Emoji kaynaklar\u0131 ve lisanslar\u0131",
  noiseCreditTitle: "Gürültü engelleme",
  noiseCredit:
    "Yapay zekâlı gürültü engelleme; Jean-Marc Valin, Mozilla ve Xiph.Org Foundation'ın " +
    "RNNoise'unu Joe Neeman'ın nnnoiseless kitaplığıyla kullanır (BSD-3-Clause).",
  noiseLicenseTrigger: "RNNoise lisansı",
  stickersCreditTitle: "Çıkartmalar",
  stickersCredit: (pack: string, author: string, license: string) => `${pack}: ${author} tarafından, ${license}`,
  soundsCreditTitle: "Arayüz sesleri",
  soundsCredit:
    "Arayüz sesleri, Daniel Belyi'nin Web Audio ile üretilen Cuelume ses kitaplığının " +
    "uyarlanmış bir kopyasıyla üretilir (MIT).",
  soundsLicenseTrigger: "Ses lisansı (MIT)",
  yes: "Evet",
  no: "Hayır",
  sharingTitle: "Paylaşım",
  usageTitle: "Kullanım",
  storageTitle: "Depolama",
  storageFile: "Veri dosyası",
  storageLastCleanup: "Son temizlik",
  storageResultNever: "Henüz çalışmadı",
  storageResultStarted: "Son seferde yarıda kaldı",
  storageResultCompacted: (when: string): string => `${when} sıkıştırıldı`,
  storageResultTooLarge: "Otomatik temizlik için çok büyük",
  storageResultNotWorth: "Temizlik gerekmedi",
  storageFreeUp: "Yer aç",
  storageFreeUpDetail: "Yappers başlarken kullanılmayan alanı geri kazanır.",
  storageCompactionQueued: "Temizlik, Yappers bir sonraki açılışında çalışır.",
  storageRequested: "İstendi",
  storageRestartNow: "Şimdi yeniden başlat",
  storageRestartFailed: "Yappers yeniden başlatılamadı. Kendin yeniden başlat.",
  oldDataTitle: "Eski veriler",
  oldDataDescription:
    "Yappers'ın kenara taşıdığı klasörler, sen silene kadar kalır. Silmek önce anahtarlarını yok eder.",
  oldDataKept: (date: string): string => `${date} tarihinde kenara alındı`,
  oldDataDatabase: "veritabanı",
  oldDataVault: "anahtarlar",
  oldDataContains: (parts: readonly string[]): string => `İçinde ${parts.join(" ve ")} var`,
  oldDataContainsNone: "İçinde veritabanı ya da anahtar yok",
  oldDataFound: "Eski veri bulundu",
  oldDataRecovered: "Kurtarıldı",
  oldDataRecover: "Kurtar",
  oldDataDelete: "Sil",
  oldDataDeleteTitle: (name: string): string => `${name} silinsin mi?`,
  oldDataDeleteDescription:
    "Bu, eski veri klasörünü kalıcı olarak siler. Önce anahtarları yok edilir; geri alınamaz.",
  oldDataDeletePrompt: (name: string): string => `Silmek için ${name} yaz.`,
  oldDataDeleteConfirm: "Eski verileri sil",
  oldDataDeleteFailed: (code: string): string =>
    commandErrorMessage("tr", code, "settings.oldDataDeleteFailed"),
  oldDataDeleted: "Eski veriler silindi.",
  oldDataReminder:
    "Eski verilerin hâlâ kenarda. Artık gerekmiyorsa sil.",
  oldDataLoadFailed: "Eski veri klasörleri okunamadı.",
  reshare: "Yeniden paylaşım",
  pause: "Duraklat",
  pauseDetail: "Sen devam ettirene kadar kopyaları paylaşma; süren aktarımlar da durur",
  resources: "Kaynaklar",
  cacheCustom: "Özel boyut",
  cacheUnit: "Boyut birimi",
  cacheSize: "Önbellek boyutu",
  cacheSizeDetail: (used: string): string =>
    `Space'lerde açtığın başkalarına ait dosyalar; az kullanılan önce gider. Sohbet dosyaları ayrı tutulur. ${used} dolu.`,
  cacheSizeNone: "Yok",
  cacheSizeUnlimited: "Sınırsız",
  contentLimit: "Kopya sınırı",
  contentLimitDetail: "Tutulacak kopya sayısı. 0: hiç tutma.",
  concurrentTransfers: "Eşzamanlı aktarımlar",
  concurrentTransfersDetail: "Aynı anda paylaşılan kopyalar. 0: hiç paylaşma.",
  uploadRate: "Yükleme hızı",
  uploadRateDetail: "Kopyalar için yükleme hızı. 0: hiç yükleme.",
  releaseCopiesTitle: "Bazı kopyalar silinsin mi?",
  contributionStale: "Bu ayarlar değişti. Güncel değerlere bakıp tekrar kaydet.",
  releaseCopiesEstimate: (count: number, bytes: string) =>
    `Yaklaşık ${count} kopya (${bytes}) silinir. Kendi yüklediklerin ve sohbetlerde gelen dosyalar kalır; tekrar indirmek ` +
    `için biri çevrimiçi olmalı.`,
  releaseCopiesConfirm: "Kaydet ve sil",
  releaseCopiesChanged: "Bu arada ayarlar değişti.",
  conditions: "Koşullar",
  network: "Ağ",
  battery: "Pil",
  content: "Kopyalar",
  usageOfLimit: (used: string, limit: string): string => `${used} / ${limit}`,
  ownUsage: "Kendi dosyaların",
  receivedUsage: "Sohbetlerde gelenler",
  ownUsageValue: (size: string, count: number): string => `${count} dosyada ${size}`,
  networkRequireAllowed: "Yalnızca kotasız ağda",
  networkAllowUnknown: "Kotalı ağda duraklat",
  networkAllowConstrained: "Kotalı ağda da",
  batteryRequireAllowed: "Yalnızca prizdeyken",
  batteryAllowUnknown: "Pildeyken duraklat",
  batteryAllowConstrained: "Pildeyken de",
  networkSignal: (signal: ContentResourceSettings["networkSignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Şu an: kotasız";
      case "constrained":
        return "Şu an: kotalı";
      case "unknown":
        return "Şu an: bu cihazda bilinmiyor";
    }
  },
  batterySignal: (signal: ContentResourceSettings["batterySignal"]): string => {
    switch (signal) {
      case "allowed":
        return "Şu an: prizde";
      case "constrained":
        return "Şu an: pilde";
      case "unknown":
        return "Şu an: bu cihazda bilinmiyor";
    }
  },
  decision: (decision: ContentResourceSettings["decision"]): string => {
    switch (decision) {
      case "allowed":
        return "Açık: kopyalar isteyen üyelerle paylaşılıyor";
      case "disabled":
        return "Kapalı: yalnızca kendi yüklediklerin paylaşılıyor";
      case "paused":
        return "Duraklatıldı: yalnızca kendi yüklediklerin paylaşılıyor";
      case "bandwidth_limit":
        return "Durdu: yükleme hızı 0";
      case "network_constrained":
        return "Bekliyor: bu ağ kotalı";
      case "battery_constrained":
        return "Bekliyor: bu cihaz pilde";
      case "serve_concurrency_limit":
        return "Durdu: eşzamanlı aktarımlar 0";
    }
  },
  storageScreenTitle: "Depolama",
  storageScreenDescription: "Bu cihazın neleri tuttuğu ve nelerin sonradan yeniden indirilebileceği.",
  storageUsageTitle: "Kullanım",
  storageUsageDescription: (total: string): string => `Bu cihazda ${total}.`,
  storageCacheDisabled: "Otomatik önbellekleme kapalı",
  storageNoLimit: "Otomatik sınır yok",
  storageOfLimit: (limit: string): string => `${limit} otomatik sınırın`,
  storageByChat: "Sohbete göre kullanım",
  storagePartial: "Bazı sohbetler okunamadı; bu sayılar alt sınırdır.",
  storageKinds: {
    attachments: "Dosyalar",
    stickers: "Çıkartmalar",
    avatars_covers: "Avatarlar ve kapaklar",
    yapp_state: "Yapp durumu",
    caches: "Önbellekler",
  },
  storageAllChats: "Tüm sohbetler",
  storageAllKinds: "Tüm türler",
  storageFilterKind: "Dosya türü",
  storageFilterChat: "Sohbet",
  storageSort: "Sırala",
  storageSortDate: "En yeni",
  storageSortSize: "En büyük",
  storageSortName: "Ad",
  storageSelectAll: "Listelenen tüm dosyaları seç",
  storageSelectFile: (name: string): string => `${name} dosyasını seç`,
  storageDelete: "Yerel kopyaları sil",
  storageDeleteSelected: (count: number): string => `${count} tanesini sil`,
  storageDeleteTitle: "Yerel kopyalar silinsin mi?",
  storageDeleteConfirm: (count: number, size: string): string =>
    `${count} dosya (${size}) bu cihazdan ayrılır. Sohbetler mesajlarını korur ve dosyalar yeniden indirilebilir.`,
  storageDeleteLastCopy: (count: number, size: string): string =>
    `${count} dosya (${size}) kendi yüklemeni veya karşı tarafın hâlâ ihtiyaç duyabileceği bir doğrudan mesaj dosyasını içeriyor. Bu son kopyalar silinirse bu cihazdan geri alınamaz.`,
  storageDeleted: (count: number): string => `${count} yerel dosya silindi.`,
  storageDeleteResult: (removed: number, failed: number): string =>
    `${removed} silindi; ${failed} kaldı.`,
  storageChanged: "Depolama listesi değişti. Gözden geçirip yeniden deneyin.",
  storageEmpty: "Bu filtrelerle eşleşen dosya yok.",
  storageOwnUpload: "Senin yüklemen",
  storageLastCopy: "Son kopya",
  storageUnshared: "Paylaşılmıyor",
  storageStopSharing: "Paylaşımı durdur",
  storageResumeSharing: "Yeniden paylaş",
  storageFilesTitle: "Dosyalar",
  storageFilesDescription: (count: number): string =>
    `Bu cihazın kaldırabileceği veya paylaşımını durdurabileceği ${count} indirilmiş dosya.`,
  storageYappsTitle: "Yapp'ler",
  storageYappsDescription:
    "Bu cihazın tuttuğu Yapp verileri. Burada silmek mesajı silmez, diğer üyeler de kendi kopyalarını tutar.",
  storageYappsEmpty: "Bu cihazda veri tutan Yapp yok.",
  storageYappWhere: {
    dm: (chat: string): string => `Özel mesaj: ${chat}`,
    channel: (chat: string): string => chat,
    room: (chat: string): string => `Uygulama odası: ${chat}`,
  },
  storageYappOpened: (date: string): string => `Son açılış: ${date}`,
  storageYappNeverOpened: "Bu cihazda açılmadı",
  storageYappSize: (size: string): string => `Yaklaşık ${size}`,
  storageYappParts: (state: string, storage: string, app: string): string =>
    `ortak durum ${state}, yerel depolama ${storage}, uygulama ${app}`,
  storageYappHosted: "Sunucusu sensin",
  storageYappKept: {
    dm: "Ortak durum mesaj geçmişinin bir parçası. Yapp’i ve verilerini bu cihazdan kaldırmak için Uygulama bilgisi bölümünde “Bu sohbetten kaldır”ı seç.",
    channel: "Bu Yapp’i sen barındırıyorsun. Barındırmayı durdurmak ve ortak durumu kaldırmak için kanaldaki Yapp mesajını sil.",
    room: "Oda bu ortak durumu kullanıyor. Herkes için sıfırdan başlamak istiyorsan oda yöneticisinden uygulamayı değiştirmesini iste.",
  },
  storageYappDelete: "Verileri sil",
  storageYappDeleteLabel: (name: string): string => `Verileri sil: ${name}`,
  storageYappDeleteTitle: (name: string): string => `Veriler silinsin mi? (${name})`,
  storageYappDeleteConfirm: (size: string): string =>
    `Yaklaşık ${size} bu cihazdan silinir: Yapp'in yerel depolaması ve ortak durumun kopyası. Mesaj sohbette kalır, diğer üyeler de kopyalarını tutar. Yapp'i yeniden açtığında ortak durum onlardan geri gelir.`,
  storageYappDeleteKeptConfirm: (size: string, hosted: boolean): string =>
    `Bu Yapp'in yerel depolamasından yaklaşık ${size} bu cihazdan silinir. ${hosted ? "Yapp'in sunucusu sen olduğun için" : "Bu sohbette"} ortak durum burada kalır. Mesaj kalır, diğer üyeler de kopyalarını tutar.`,
  storageYappDeleteAll: "Tüm Yapp verilerini sil",
  storageYappDeleteAllTitle: "Bu cihazdaki tüm Yapp verileri silinsin mi?",
  storageYappDeleteAllConfirm: (count: number, size: string): string =>
    `${count} Yapp, yaklaşık ${size}. Mesajlar ve korunan ortak durum kalır. Bu cihazdaki yerel veriler kalıcı olarak silinir.`,
  storageYappDeleted: (size: string): string => `Yapp verileri silindi, ${size} boşaldı.`,
  storageYappDeleteResult: (cleared: number, failed: number): string =>
    `${cleared} silindi; ${failed} kaldı.`,
  storageYappAutoTitle: "Otomatik temizlik",
  storageYappAuto:
    "Bir Yapp'in yerel verileri, mesajı silinince silinir. Bu cihazda 30 gün açılmayan Yapp'ten yalnızca sohbetten geri alınabilen ortak durum temizlenir; Yapp'in kendi depolaması sen silene kadar kalır. Sunucusu olduğun Yapp'ler kalır.",
  storageYappAutoPending: "İlk kontrol, uygulama açıldıktan kısa süre sonra yapılır.",
  storageYappAutoNone: (date: string): string => `Temizlenecek bir şey yok. Son kontrol: ${date}.`,
  storageYappAutoFreed: (size: string, count: number, date: string): string =>
    `Uygulama açıldığından beri ${count} Yapp için ${size} boşaltıldı. Son kontrol: ${date}.`,
  storageLimitTitle: "Otomatik önbellek sınırı",
  storageLimitDescription:
    "Sınıra ulaşınca önce başkalarının en eski dosyaları kaldırılır. Senin yüklemelerin ve DM dosyaların kalır; açtığın dosya yeniden indirilir.",
  storageLimit: "Önbellek sınırı",
  storageLimitSaved: "Depolama sınırı kaydedildi.",
  storagePruneTitle: "Yer aç",
  storagePruneDescription: "Daha eski yerel kopyaları en eskiden başlayarak kaldır. Son kopyalar kalır.",
  storagePrune: "Eski kopyaları kaldır",
  storagePruneAges: {
    2592000000: {
      label: "30 günden eski",
      confirm: "Seçilen sohbet ve türde 30 günden daha eski yerel kopyalar kaldırılsın mı? Sohbetlerdeki mesajlar ve dosyalar kalır.",
    },
    7776000000: {
      label: "90 günden eski",
      confirm: "Seçilen sohbet ve türde 90 günden daha eski yerel kopyalar kaldırılsın mı? Sohbetlerdeki mesajlar ve dosyalar kalır.",
    },
    31536000000: {
      label: "Bir yıldan eski",
      confirm: "Seçilen sohbet ve türde bir yıldan daha eski yerel kopyalar kaldırılsın mı? Sohbetlerdeki mesajlar ve dosyalar kalır.",
    },
  },
  storagePruned: (removed: number, size: string, failed: number): string =>
    `${removed} dosya (${size}) kaldırıldı${failed > 0 ? `; ${failed} kaldı` : ""}.`,
  storagePruneTarget: "Hedef boyut",
  storagePruneToSize: "Küçült",
  storagePruneTargetDescription: (size: string): string =>
    `Seçilen sohbet ve türde kaldırabileceğin kopyalar: ${size}. Küçültme, sığana kadar en eskiden başlayarak kaldırır.`,
  storagePruneTargetConfirm: (size: string): string =>
    `Seçilen sohbet ve türde en fazla ${size} kalana kadar en eski yerel kopyalar kaldırılsın mı? Son kopyalar, sohbetlerdeki mesajlar ve dosyalar kalır.`,
  error: (code: string): string => commandErrorMessage("tr", code, "settings.error"),
};
