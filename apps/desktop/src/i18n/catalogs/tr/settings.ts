import type { ContentResourceSettings } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const settingsMessages: MessageCatalog["settings"] = {
  accountBackupImport: "Yedek dosyasını içe aktar",
  accountBackupImporting: "İçe aktarılıyor…",
  accountBackupImportConfirmTitle: "Yedek dosyası içe aktarılsın mı?",
  accountBackupImportConfirm: "Arkadaşlar, Space'ler, engeller ve profiliniz birleştirilir. Bu hesaptaki daha yeni değişiklikler korunur. Ayarlar yedekten gelir.",
  accountBackupImportConfirmLabel: "Dosya seç",
  accountBackupImported: (contacts: number, spaces: number, blocks: number) => `Yedek içe aktarıldı: ${contacts} arkadaş, ${spaces} Space, ${blocks} engel.`,
  accountBackupImportLeft: "Bazı kayıtlar arkadaşlarınız veya cihazlarınız eşitlendikçe görünür.",
  accountBackupImportOlder: "Bu kopya en yeni yedeğinizden eski; ayarlarınız korundu.",
  accountBackupImportRestart: "Ayarları uygulamak için yeniden başlat",
  accountBackupImportFailed: (code: string) => code.startsWith("account_export_") ? "Uygulamanın kilidini açın ve gerekiyorsa parolanızı girin." : code === "account_import_owner_mismatch" ? "Bu yedek başka bir hesaba ait." : code === "account_import_conflict" ? "Bu kopya en yeni yedeğinizle çakışıyor. Başka bir dosya seçin." : code === "account_import_file_changed" ? "Dosya okunurken değişti. Yeniden seçin." : code === "account_import_too_large" ? "Bu dosya bir yedek için fazla büyük." : code === "account_import_unsupported" ? "Bu yedek için uygulamanın daha yeni bir sürümü gerekiyor." : "Bu dosya içe aktarılamadı. Hesabınız değişmedi.",
  accountBackupPendingImport: "Bir yedek içe aktarımının tamamlanması bekleniyor.",
  accountBackupFinishImport: "İçe aktarımı tamamla",
  accountBackupFriendsToggle: "Güvendiğim arkadaşları koru: yedekleri sakla ve gönder",
  accountBackupFriendsOffTitle: "Arkadaşlara yedekleme kapatılsın mı?",
  accountBackupFriendsOffDescription: "Yedek arkadaşlarınız yedeğinizi saklamayı bırakır, siz de onlarınkini saklamayı bırakırsınız.",
  accountBackupFriendsOffConfirm: "Kapat",
  accountBackupBuddiesTitle: "Yedek arkadaşları",
  accountBackupBuddiesDescription: "Birbirine güvenen arkadaşlar, birbirinin yedeğinin şifreli bir kopyasını saklar.",
  accountBackupHeldTotal: (friends: number, size: string) => `${friends} arkadaş için yedek saklıyorsunuz (${size}).`,
  accountBackupWaitingUnlock: "Yedek için kilidin açılması bekleniyor.",
  accountBackupFinishPrompt: "Yedek dosyanız içe aktarılmaya hazır.",
  accountBackupNoFriends: "Yedek arkadaşı seçmek için arkadaş ekleyin.",
  accountBackupBuddyVerified: (ago: string) => `Yedeğinizi saklıyor, doğrulandı: ${ago}`,
  accountBackupBuddyVerifiedNow: "Yedeğinizi saklıyor, az önce doğrulandı",
  accountBackupBuddyMutual: "Size de güveniyor; henüz doğrulanmadı",
  accountBackupBuddyWaiting: "Onun da size güvenmesi bekleniyor",
  accountBackupBuddyTrustsYou: "Size güveniyor",
  accountBackupBuddyHolding: (size: string) => `Onun yedeğini saklıyorsunuz (${size})`,
  accountBackupStopTitle: (name: string) => `${name} için güven kaldırılsın mı?`,
  accountBackupStopDescription: "Onun yedeğini saklamayı bırakırsınız, o da sizinkini saklamayı bırakır.",
  accountBackupStopConfirm: "Güveni kaldır",
  accountBackupBuddyFailed: (code: string) => code === "backup_buddy_not_friend" ? "Yalnızca arkadaşlar yedek arkadaşı olabilir." : code.startsWith("account_export_") ? "Uygulamanın kilidini açın ve gerekiyorsa parolanızı girin." : "Kaydedilemedi. Yeniden deneyin.",
  accountBackupBackUpNow: "Şimdi arkadaşlara yedekle",
  accountBackupBackingUp: "Yedekleniyor…",
  accountBackupLast: (when: string) => `Son yedek ${when}`,
  accountBackupNone: "Arkadaşlarınız için henüz yedek yok.",
  accountBackupJustNow: "az önce",
  accountBackupUnverified: "14 gündür hiçbir güvenilen arkadaş yedeğinizi doğrulamadı.",
  accountBackupTitle: "Hesap yedeği",
  accountBackupWarning: "Bu, verilerinize her zaman ulaşabileceğinizi garanti etmez. En iyi yedek, kendi kopyanızı saklamak (dışa aktarmak) veya hesabınızı başka bir cihazla eşitlemektir.",
  accountBackupPassword: "Gerekiyorsa parola",
  accountBackupPasswordHint: "Sistem anahtar deposunu kullanmak için boş bırakın. Yedek kurtarma sözcüklerinizle şifrelenir ve mesaj geçmişi içermez.",
  accountBackupRevealPassword: "Parolayı göster",
  accountBackupExport: "Hesap yedeğini dışa aktar",
  accountBackupSaving: "Dışa aktarılıyor…",
  accountBackupSaved: (destination: string) => `Hesap yedeği kaydedildi: ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) => `Yedek yazıldı: ${destination}; diske kalıcı yazıldığı doğrulanamadı.`,
  accountBackupFailed: (code: string) => code === "account_export_protected_path" ? "Uygulamanın veri klasörü dışında bir yedek dosyası seçin. Hesabınız ve önceki yedeğiniz korundu." : code === "account_export_root_unavailable" ? "Dışa aktarım için bu cihazda hesap yönetici erişimi gerekiyor. Cihazlar bölümünden açın veya yönetici cihazından dışa aktarın." : code === "account_export_unlock_unavailable" ? "Hesap anahtarının kilidi açılamadı. Bu cihazın anahtar deposunu kontrol edip yeniden deneyin." : code === "account_export_waiting_unlock" ? "Yedek için kilidin açılması bekleniyor. Uygulamanın kilidini açın ve gerekiyorsa parolanızı girin." : code === "account_export_stale" ? "Dışa aktarım sırasında hesabınız değişti. Yeniden deneyin." : code === "account_export_too_large" ? "Bu yedek teknik boyut sınırını aşıyor. Önceki yedeğiniz korundu." : code === "account_export_incomplete" ? "İlişki kanıtları eksik. Önceki yedeğiniz korundu." : "Hesap yedeği kaydedilemedi. Önceki yedeğiniz korundu.",

  routeTitle: "Ayarlar",
  mobileMediaTitle: "Medya indirmeleri",
  mobileCellularMedia: "Hücresel veride medya indir",
  mobileCellularMediaDetail: "Varsayılan olarak kapalı: otomatik medya indirmeleri Wi-Fi kullanır. Her bağlantıda dosyaya dokunarak indirmeyi başlatabilirsin.",
  mobileDataStorage: "Veri ve depolama",
  changeSection: "Ayarlar bölümünü değiştir",
  groupAccount: "Hesap",
  groupExperience: "Deneyim",
  groupNetwork: "Ağ",
  groupSystem: "Sistem",
  sectionProfile: "Profil",
  sectionAppearance: "Görünüm",
  sectionLanguage: "Dil",
  sectionPrivacy: "Gizlilik",
  sectionContribution: "İçerik katkısı",
  sectionNetwork: "Aktarma sunucuları",
  sectionDevices: "Cihazlar",
  sectionAbout: "Hakkında",
  sectionVoice: "Ses",
  scopeAccount: "Hesap",
  scopeDevice: "Bu cihaz",
  languageSectionTitle: "Dil ve bölge",
  languageDescription: "Bu cihazın kullandığı dil ve bölgesel biçimlendirme.",
  languagePickerLabel: "Arayüz dilini seç",
  languageSystem: (resolved: string): string => `Sistem varsayılanı (${resolved})`,
  languageAppliesImmediately: "Yalnızca bu cihazda, hemen uygulanır.",
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profil",
  profileDescription: "Profilin, arkadaşlarının gördüğü gibi.",
  profileBanner: "Kapak",
  profileSaved: "Profil bu cihaza kaydedildi.",
  profileRefreshPending:
    "Profil güncellemesi uygulanmış olabilir. Geçerli hesap durumu yenilendi.",
  profileRefreshFailed:
    "Profil güncellemesi uygulanmış olabilir, ancak geçerli hesap durumu yenilenemedi.",
  profileStale:
    "Bu taslak açıkken profil değişti. Kaydetmeden önce taslağı sıfırla.",
  resetDraft: "Taslağı sıfırla",
  unsavedChanges: "Kaydedilmemiş değişiklikler",
  discardChanges: "Vazgeç",
  statusNotPresence: "Arkadaşlarına görünür, çevrimiçi durumun değil.",
  appearanceTitle: "Görünüm",
  appearanceDescription:
    "Sistem erişilebilirlik ayarları önceliklidir.",
  renderingTitle: "Görüntüleme",
  material: "Materyal",
  materialGlass: "Cam",
  materialTinted: "Tonlu",
  materialSolid: "Katı",
  materialDescription:
    "Cam yüzeylerin nasıl göründüğü. Azaltılmış saydamlık ve zorlanmış renkler her zaman Katı kullanır.",
  motion: "Hareket",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  motionDescription: "Yappers'ın ne kadar hareket kullandığı.",
  portals: "Portal geçişleri",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",
  portalsDescription: "Space'ler arası geçişin nasıl oynatıldığı.",
  playPreview: "Oynat",
  portalPreviewLabel: "Portal önizlemesi",
  ambientEffects: "Ortam efektleri",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",
  ambientDescription: "Arka plan hareketi: dünya kayması, bulutlar, parıltılar.",
  density: "Yoğunluk",
  densityComfortable: "Rahat",
  densityCompact: "Kompakt",
  densityDescription: "Liste ve satırların aralığı.",
  homePlace: "Ana mekan",
  homePlaceDescription: "Ana Sayfa'nın gösterdiği mekan. Yalnızca bu cihazda saklanır.",
  autoTunedNote: "Bu cihazın grafikleri için seçildi.",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Önizlemeyi iptal et",
  previewBarLabel: "Önizleme",
  previewNote: "Değişiklikleri önizliyorsun. Koru; yoksa bu sayfadan çıkınca geri alınır.",
  resetAppearance: "Görünümü sıfırla",
  resetAppearanceConfirmTitle: "Görünüm sıfırlansın mı?",
  resetAppearanceConfirmBody:
    "Bu, bu cihazdaki her görünüm ayarını varsayılanlarına döndürür.",
  resetAppearanceConfirmAction: "Sıfırla",
  appearanceSaveError: "Görünüm bu cihazda kaydedilemedi.",
  privacyTitle: "Kimlik ve gizlilik",
  privacyDescription:
    "Hesap herkese açık anahtarı kimliktir; görünen adlar global olarak benzersiz değildir.",
  privacyRootTitle: "Kurtarma kelimeleri",
  privacyRoot:
    "Hesabı kurtarma kelimelerin yönetir. Günlük işlerde her cihaz kendi anahtarlarıyla imzalar.",
  privacyRestoreTitle: "Kelimelerle geri yükleme",
  privacyRestore: "Kurtarma kelimelerin hesabını geri getirir, geçmişini getirmeyebilir.",
  privacyRelationshipTitle: "Kişiler",
  privacyRelationship:
    "Hakkında ve durumunu yalnızca kabul ettiğin kişiler görür. Diğerleri yalnızca adını görür.",
  privacyAddressTitle: "IP adresin",
  privacyAddress:
    "Bağlantılar mümkün olduğunda doğrudandır; bu yüzden konuştuğun, aradığın ya da dosya paylaştığın kişiler IP adresini görebilir. Aktarma sunucuları da görür.",
  contributionTitle: "İçerik katkısı",
  contributionDescription:
    "Bu cihazın diğer üyelerin dosyalarından ne kadarını tuttuğu ve bunları nasıl aktardığı.",
  contributionBoundary:
    "Yeniden paylaşım, diğer üyelerin Space dosyalarından indirdiğin kopyaları isteyen üyelere sunar; böylece gönderen çevrimdışıyken de dosyaya ulaşılır. Kendi yüklediklerin bu ayarlar ne derse desin her zaman tutulur ve sen çevrimiçiyken sunulur. Doğrudan mesajlarda aldığın dosyalar asla yeniden paylaşılmaz, ama kopya sayılır. Kopyalar şifreli kalır. 0 değeri hiçbir zaman demektir.",
  contributionSaved: "Katkı ilkesi kaydedildi.",
  contributionRefreshPending:
    "İlke uygulanmış olabilir. Düzenlemeye devam etmeden önce geçerli ilke tekrar alındı.",
  devicesTitle: "Cihazlar",
  devicesDescription:
    "Hesabında oturum açık olan cihazlar ve bu cihazın onları yönetip yönetemediği.",
  manageDevices: "Cihazları yönet",
  voiceTitle: "Ses",
  voiceDescription:
    "Space ses kanallarının kullandığı mikrofon ve hoparlör ile nasıl konuştuğun. Yalnızca bu cihazda saklanır.",
  voiceKeyboardTitle: "Klavye",
  voiceDesktopOnly: "Klavye kısayolları ve bas konuş masaüstünde kullanılabilir.",
  advancedSecurityDesktopOnly: "Mobil v1'de panik kısayolları, baskı altında kullanılan parola ve hareketsizlik temizliği masaüstünde kullanılabilir.",
  aboutTitle: "Hakkında",
  windowsStartupTitle: "Başlangıç",
  startWithWindows: "Windows ile başlat",
  startWithWindowsDescription: "Bu cihazda Windows oturumunu açtığında Yappers'ı başlat.",
  windowsStartupFailed: "Windows başlangıcı okunamadı veya değiştirilemedi. Tekrar dene.",
  schemaVersion: "Veri biçimi sürümü",
  supportedSchemaVersion: "Bu uygulamanın okuduğu en yeni veri biçimi",
  storeOpen: "Yerel veriler açık",
  contentDegraded: "Dosya deposunda sorun var",
  coarseNetwork: "Ağ",
  fontsTitle: "Yazı tipleri",
  fontLicensesTrigger: "Üçüncü taraf yazı tipi lisansları (Monda, Fira Code)",
  iconsTitle: "Simgeler",
  iconsCredit: (authors: string, site: string, license: string) =>
    `Simgeler: ${authors}. Kaynak: ${site} (${license})`,
  iconLicenseTrigger: "Simge lisansı (CC BY 3.0)",
  emojiCreditTitle: "Emoji",
  emojiGraphicsCredit: "Twemoji \u00e7izimleri Twitter ve katk\u0131da bulunanlara aittir; jdecked/twemoji taraf\u0131ndan s\u00fcrd\u00fcr\u00fcl\u00fcr ve Creative Commons At\u0131f 4.0 (CC BY 4.0) ile sunulur. Kaynak: github.com/jdecked/twemoji. Lisans: creativecommons.org/licenses/by/4.0/.",
  emojiDataCredit: "Emoji verileri Emojibase (MIT), a\u00e7\u0131klamalar Unicode CLDR (Unicode License v3) kaynakl\u0131d\u0131r. \u00c7izimler ve veriler uygulamada yerel olarak bulunur.",
  emojiLicenseTrigger: "Emoji kaynaklar\u0131 ve lisanslar\u0131",
  noiseCreditTitle: "Gürültü engelleme",
  noiseCredit:
    "Yapay zekâ gürültü engelleme, Jean-Marc Valin, Mozilla ve Xiph.Org Foundation'ın RNNoise'unu, Joe Neeman'ın nnnoiseless kitaplığı üzerinden kullanır (BSD-3-Clause).",
  noiseLicenseTrigger: "Gürültü engelleme lisansı (BSD-3-Clause)",
  soundsCreditTitle: "Arayüz sesleri",
  soundsCredit:
    "Arayüz sesleri, Daniel Belyi'nin Web Audio ile sentezlenen özenle seçilmiş etkileşim seslerinden oluşan Cuelume kitaplığının uyarlanmış bir kopyasıyla üretilir (MIT).",
  soundsLicenseTrigger: "Arayüz sesleri lisansı (MIT)",
  yes: "Evet",
  no: "Hayır",
  sharingTitle: "Paylaşım",
  usageTitle: "Kullanım",
  reshare: "Yeniden paylaşım",
  pause: "Duraklat",
  pauseDetail: "Devam ettirene kadar kopyaları sunmayı durdur, süren aktarımlar dahil",
  resources: "Kaynaklar",
  diskLimit: "Disk sınırı",
  diskLimitDetail:
    "Başkalarının dosyalarının kopyaları için alan; en uzun süredir kullanılmayanlar önce gider. 0: hiçbirini tutma.",
  contentLimit: "İçerik sınırı",
  contentLimitDetail: "Tutulacak kopya sayısı. 0: hiçbirini tutma.",
  concurrentTransfers: "Eşzamanlı aktarımlar",
  concurrentTransfersDetail: "Aynı anda sunulan kopyalar. 0: kopyaları hiç sunma.",
  uploadRate: "Yükleme hızı",
  uploadRateDetail: "Kopyalar için yükleme hızı. 0: kopyaları hiç yükleme.",
  retention: "Saklama süresi",
  retentionDetail: "Bu kadar süre kullanılmayan kopyayı bırak. 0: yaşı yüzünden hiç bırakma.",
  releaseCopiesTitle: "Bazı kopyalar bırakılsın mı?",
  contributionStale: "Bu ayarlar değişti. Güncel değerleri gözden geçirip yeniden kaydet.",
  releaseCopiesEstimate: (count: number, bytes: string) => `Bu ayarların ${count} kopyayı (${bytes}) bırakması bekleniyor. Yeni kopyalar veya son kullanım bu tahmini değiştirebilir; disk alanı daha sonra geri kazanılabilir. Yüklemelerin ve DM dosyaların korunur. Bırakılan dosyayı yeniden almak için onu tutan birinin çevrimiçi olması gerekir.`,
  releaseCopiesConfirm: "Kaydet ve bırak",
  releaseCopiesChanged: "Sen karar verirken bu ayarlar değişti.",
  conditions: "Koşullar",
  network: "Ağ",
  battery: "Pil",
  diskUsage: "Başkalarının dosyalarının kopyaları",
  content: "Kopyalar",
  usageOfLimit: (used: string, limit: string): string => `${used} / ${limit}`,
  ownUsage: "Yüklemelerin ve DM dosyaların",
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
        return "Açık: kopyalar isteyen üyelere sunuluyor";
      case "disabled":
        return "Kapalı: yalnızca kendi yüklediklerin sunuluyor";
      case "paused":
        return "Duraklatıldı: yalnızca kendi yüklediklerin sunuluyor";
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
  error: (code: string): string => {
    if (code === "content_resource_policy_refresh_pending") {
      return "Ayarlar kaydedildi, ancak geçerli durum okunamadı.";
    }
    return code === "content_resource_policy_failed"
      ? "Kaynak ilkesi kaydedilemedi."
      : "İçerik ayarları yüklenemedi.";
  },
};
