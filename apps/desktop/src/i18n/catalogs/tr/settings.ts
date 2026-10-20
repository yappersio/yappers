import { commandErrorMessage } from "../../commandErrors";
import type { ContentResourceSettings } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const settingsMessages: MessageCatalog["settings"] = {
  downloadsTitle: "İndirilenler",
  downloadsDm: "Özel mesaj",
  downloadsRefresh: "Yenile",
  downloadsNext: "Devam",
  downloadsContinueHint: "Dosyaları kontrol etmeye devam et.",
  downloadsEmpty: "Kontrol edilen sohbetlerde bu cihazda başka dosya yok.",
  downloadsPartial: "Bazı sohbetler okunamadı. Diğerleri kontrol edildi. Tekrar denemek için yenile.",
  downloadsSentByYou: "Sen gönderdin",
  downloadsRemove: "Kaldır",
  downloadsRemoveTitle: "Bu cihazdan kaldırılsın mı?",
  downloadsConfirm: "Bu dosyayı bu cihazdan kaldıralım mı? Arkadaşların ve Space üyeleri onu artık senden indiremez; dosyayı tutan başka biri varsa ondan alabilirler.",
  downloadsChanged: "Dosya veya oturumun değişti. Yenileyip tekrar dene.",
  downloadsRemoved: "Dosya bu cihazdan kaldırıldı.",
  downloadsError: (code: string) => code === "download_held" ? "Dosya kullanımda veya bu cihazda saklanması gerekiyor. Serbest kaldığında tekrar dene." :
    code === "download_sent_by_you" ? "Senin gönderdiğin dosyalar bu cihazda tutulur." :
    code === "download_changed" ? "Dosya veya oturumun değişti. Yenileyip tekrar dene." : "Dosya işlemi tamamlanamadı. Yenileyip tekrar dene.",
  accountBackupImport: "Yedek dosyasını içe aktar",
  accountBackupImporting: "İçe aktarılıyor…",
  accountBackupImportConfirmTitle: "Yedek dosyası içe aktarılsın mı?",
  accountBackupImportConfirm: "Arkadaşların, Space'lerin, engellediklerin ve profilin birleştirilir. Bu hesaptaki daha yeni değişiklikler korunur. Ayarlar yedekten gelir.",
  accountBackupImportConfirmLabel: "Dosya seç",
  accountBackupImported: (contacts: number, spaces: number, blocks: number) => `Yedek içe aktarıldı: ${contacts} arkadaş, ${spaces} Space, ${blocks} engel.`,
  accountBackupImportLeft: "Bazı kayıtlar arkadaşların ya da cihazların eşitlendikçe görünür.",
  accountBackupImportOlder: "Bu kopya en yeni yedeğinden eski; ayarların korundu.",
  accountBackupImportRestart: "Ayarları uygulamak için yeniden başlat",
  accountBackupImportFailed: (code: string) => commandErrorMessage("tr", code, "settings.accountBackupImportFailed"),
  accountBackupPendingImport: "Bir yedeğin içe aktarılması bekleniyor.",
  accountBackupFinishImport: "İçe aktarmayı tamamla",
  accountBackupFriendsToggle: "Güvendiğim arkadaşlarla yedekleşelim",
  accountBackupFriendsOffTitle: "Arkadaşlarla yedekleme kapatılsın mı?",
  accountBackupFriendsOffDescription: "Arkadaşların senin yedeğini, sen de onlarınkini saklamayı bırakırsın.",
  accountBackupFriendsOffConfirm: "Kapat",
  accountBackupBuddiesTitle: "Yedekleştiğin arkadaşlar",
  accountBackupBuddiesDescription: "Birbirine güvenen arkadaşlar birbirinin yedeğini şifreli olarak saklar.",
  accountBackupHeldTotal: (friends: number, size: string) => `${friends} arkadaşın yedeğini saklıyorsun (${size}).`,
  accountBackupWaitingUnlock: "Yedek için kilidin açılması bekleniyor.",
  accountBackupFinishPrompt: "Yedek dosyan içe aktarılmaya hazır.",
  accountBackupNoFriends: "Yedekleşmek için önce arkadaş ekle.",
  accountBackupBuddyVerified: (ago: string) => `Yedeğini saklıyor, doğrulandı: ${ago}`,
  accountBackupBuddyVerifiedNow: "Yedeğini saklıyor, az önce doğrulandı",
  accountBackupBuddyMutual: "O da sana güveniyor; henüz doğrulanmadı",
  accountBackupBuddyWaiting: "Onun da sana güvenmesi bekleniyor",
  accountBackupBuddyTrustsYou: "Sana güveniyor",
  accountBackupBuddyHolding: (size: string) => `Onun yedeğini saklıyorsun (${size})`,
  accountBackupStopTitle: (name: string) => `${name} için güven kaldırılsın mı?`,
  accountBackupStopDescription: "Sen onun yedeğini, o da seninkini saklamayı bırakır.",
  accountBackupStopConfirm: "Güveni kaldır",
  accountBackupBuddyFailed: (code: string) => commandErrorMessage("tr", code, "settings.accountBackupBuddyFailed"),
  accountBackupBackUpNow: "Şimdi yedekle",
  accountBackupBackingUp: "Yedekleniyor…",
  accountBackupLast: (when: string) => `Son yedek ${when}`,
  accountBackupNone: "Arkadaşlarında henüz yedeğin yok.",
  accountBackupJustNow: "az önce",
  accountBackupUnverified: "14 gündür hiçbir arkadaşın yedeğini doğrulamadı.",
  accountBackupTitle: "Hesap yedeği",
  accountBackupWarning: "Bu yedeğin her zaman geri geleceği garanti değil. En güvenlisi hesabını başka bir cihazınla da eşleştirmek.",
  accountBackupPassword: "Uygulama parolası",
  accountBackupPasswordTitle: "Uygulama parolanı gir",
  accountBackupPasswordReason: "Yedeği hesap anahtarın imzalar; anahtarı uygulama parolası açar.",
  accountBackupPasswordContinue: "Devam et",
  accountBackupRevealPassword: "Parolayı göster",
  accountBackupExport: "Hesap yedeğini dışa aktar",
  accountBackupSaving: "Dışa aktarılıyor…",
  accountBackupSaved: (destination: string) => `Hesap yedeği kaydedildi: ${destination}`,
  accountBackupDurabilityUnconfirmed: (destination: string) => `Yedek yazıldı: ${destination}; diske tam yazıldığı doğrulanamadı.`,
  accountBackupFailed: (code: string) => commandErrorMessage("tr", code, "settings.accountBackupFailed"),

  routeTitle: "Ayarlar",
  mobileMediaTitle: "Medya indirmeleri",
  mobileCellularMedia: "Hücresel veride video ve dosya indir",
  mobileCellularMediaDetail: "Fotoğraflar her zaman iner. Video ve diğer dosyalar Wi-Fi'ı bekler; dokunarak her zaman indirebilirsin.",
  mobileDataStorage: "Veri ve depolama",
  changeSection: "Ayarlar bölümünü değiştir",
  groupAccount: "Hesap",
  groupExperience: "Tercihler",
  groupNetwork: "Ağ",
  groupSystem: "Sistem",
  sectionProfile: "Profil",
  sectionAppearance: "Görünüm",
  sectionLanguage: "Dil",
  sectionPrivacy: "Gizlilik",
  sectionContribution: "Dosya paylaşımı",
  sectionNetwork: "Aktarma sunucuları",
  sectionDevices: "Cihazlar",
  sectionAbout: "Hakkında",
  sectionVoice: "Ses",
  scopeAccount: "Hesap",
  scopeDevice: "Bu cihaz",
  languageSectionTitle: "Dil ve bölge",
  languagePickerLabel: "Arayüz dilini seç",
  languageSystem: (resolved: string): string => `Sistem varsayılanı (${resolved})`,
  languageAppliesImmediately: "Yalnızca bu cihazda, hemen geçerli.",
  languageNames: {
    en: "English",
    tr: "Türkçe",
  },
  profileTitle: "Profil",
  profileDescription: "Arkadaşlarının gördüğü profilin.",
  profileBanner: "Kapak",
  profileSaved: "Profil bu cihaza kaydedildi.",
  profileSavedOffline: "Tekrar çevrimiçi olunca paylaşılır.",
  profileRefreshPending:
    "Profil güncellenmiş olabilir. Hesap bilgileri yenilendi.",
  profileRefreshFailed:
    "Profil güncellenmiş olabilir ama hesap bilgileri yenilenemedi.",
  profileStale:
    "Sen düzenlerken profil değişti. Kaydetmeden önce taslağı sıfırla.",
  resetDraft: "Taslağı sıfırla",
  unsavedChanges: "Kaydedilmemiş değişiklikler",
  discardChanges: "Vazgeç",
  statusNotPresence: "Arkadaşların görür; çevrimiçi olduğunu göstermez.",
  appearanceTitle: "Görünüm",
  appearanceDescription:
    "Sistemin erişilebilirlik ayarları önce gelir.",
  renderingTitle: "Görüntüleme",
  material: "Yüzey",
  materialGlass: "Cam",
  materialTinted: "Renkli",
  materialSolid: "Düz",
  materialDescription:
    "Cam yüzeylerin görünüşü. Saydamlığı azalt ya da yüksek karşıtlık açıksa hep Düz olur.",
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
  ambientDescription: "Arka plan hareketi: dünya kayması, bulutlar, parıltılar.",
  density: "Yoğunluk",
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
  densityDescription: "Liste ve satır aralığı.",
  homePlace: "Ana sayfa arka planı",
  homePlaceDescription: "Ana sayfanın arka planı. Yalnızca bu cihazda saklanır.",
  autoTunedNote: "Bu cihazın ekran kartına göre seçildi.",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Vazgeç",
  previewBarLabel: "Önizleme",
  previewNote: "Önizliyorsun. Korumazsan sayfadan çıkınca geri alınır.",
  resetAppearance: "Görünümü sıfırla",
  resetAppearanceConfirmTitle: "Görünüm sıfırlansın mı?",
  resetAppearanceConfirmBody:
    "Bu cihazdaki tüm görünüm ayarları varsayılana döner.",
  resetAppearanceConfirmAction: "Sıfırla",
  appearanceSaveError: "Görünüm bu cihazda kaydedilemedi.",
  privacyTitle: "Kimlik ve gizlilik",
  privacyDescription:
    "Kimliğin hesabının açık anahtarıdır; aynı görünen adı başkası da kullanabilir.",
  privacyRootTitle: "Kurtarma kelimeleri",
  privacyRoot:
    "Hesabını kurtarma kelimelerin yönetir. Günlük işlerde her cihaz kendi anahtarını kullanır.",
  privacyRestoreTitle: "Kelimelerle geri yükleme",
  privacyRestore: "Kurtarma kelimelerin hesabını geri getirir, geçmişini getirmeyebilir.",
  privacyRelationshipTitle: "Kişiler",
  privacyRelationship:
    "Hakkında ve durumunu yalnızca arkadaşların görür. Diğerleri yalnızca adını görür.",
  privacyAddressTitle: "IP adresin",
  privacyAddress:
    "Standart modda doğrudan bağlandığın kişiler IP adresini görebilir. Gizli modda yalnızca relay görür. Bağlantı önizlemelerini açarsan sitelere doğrudan bağlanırlar.",
  contributionTitle: "Dosya paylaşımı",
  contributionDescription:
    "Bu cihaz başkalarının dosyalarından ne kadar tutsun ve paylaşsın.",
  contributionBoundary:
    "Yeniden paylaşım, Space'lerden indirdiğin dosyaları isteyen üyelere verir; gönderen çevrimdışıyken de dosyaya ulaşılır. Kendi yüklediklerin hep tutulur. Özel mesajlarda aldığın dosyalar hiç paylaşılmaz. Kopyalar şifreli kalır. 0, hiç demek.",
  contributionSaved: "Dosya paylaşımı ayarları kaydedildi.",
  contributionRefreshPending:
    "Ayarlar uygulanmış olabilir. Güncel ayarlar yeniden yüklendi.",
  devicesTitle: "Cihazlar",
  devicesDescription:
    "Hesabında oturumu açık cihazlar.",
  manageDevices: "Cihazları yönet",
  voiceTitle: "Ses",
  voiceDescription:
    "Aramalarda ve ses kanallarında mikrofon ve hoparlör. Yalnızca bu cihazda saklanır.",
  voiceKeyboardTitle: "Klavye",
  aboutTitle: "Hakkında",
  windowsStartupTitle: "Başlangıç",
  startWithWindows: "Windows ile başlat",
  startWithWindowsDescription: "Windows'ta oturum açınca Yappers da açılsın.",
  windowsStartupFailed: "Başlangıç ayarı okunamadı ya da değiştirilemedi. Tekrar dene.",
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
    "Yapay zekâlı gürültü engelleme; Jean-Marc Valin, Mozilla ve Xiph.Org Foundation'ın RNNoise'unu Joe Neeman'ın nnnoiseless kitaplığıyla kullanır (BSD-3-Clause).",
  noiseLicenseTrigger: "Gürültü engelleme lisansı (BSD-3-Clause)",
  soundsCreditTitle: "Arayüz sesleri",
  soundsCredit:
    "Arayüz sesleri, Daniel Belyi'nin Web Audio ile üretilen Cuelume ses kitaplığının uyarlanmış bir kopyasıyla çalınır (MIT).",
  soundsLicenseTrigger: "Arayüz sesleri lisansı (MIT)",
  yes: "Evet",
  no: "Hayır",
  sharingTitle: "Paylaşım",
  usageTitle: "Kullanım",
  reshare: "Yeniden paylaşım",
  pause: "Duraklat",
  pauseDetail: "Sen devam ettirene kadar kopyaları paylaşma; süren aktarımlar da durur",
  resources: "Kaynaklar",
  diskLimit: "Disk sınırı",
  diskLimitDetail:
    "Başkalarının dosyaları için ayrılan yer; en uzun süredir kullanılmayan önce gider. 0: hiç tutma.",
  contentLimit: "Kopya sınırı",
  contentLimitDetail: "Tutulacak kopya sayısı. 0: hiç tutma.",
  concurrentTransfers: "Eşzamanlı aktarımlar",
  concurrentTransfersDetail: "Aynı anda paylaşılan kopyalar. 0: hiç paylaşma.",
  uploadRate: "Yükleme hızı",
  uploadRateDetail: "Kopyalar için yükleme hızı. 0: hiç yükleme.",
  retention: "Saklama süresi",
  retentionDetail: "Bu süre kullanılmayan kopyayı sil. 0: süreye bakma.",
  releaseCopiesTitle: "Bazı kopyalar silinsin mi?",
  contributionStale: "Bu ayarlar değişti. Güncel değerlere bakıp tekrar kaydet.",
  releaseCopiesEstimate: (count: number, bytes: string) => `Bu ayarlarla yaklaşık ${count} kopya (${bytes}) silinir. Yüklediklerin ve özel mesaj dosyaların kalır. Silinen bir dosyayı tekrar almak için onu tutan birinin çevrimiçi olması gerekir.`,
  releaseCopiesConfirm: "Kaydet ve sil",
  releaseCopiesChanged: "Bu arada ayarlar değişti.",
  conditions: "Koşullar",
  network: "Ağ",
  battery: "Pil",
  diskUsage: "Başkalarının dosyalarının kopyaları",
  content: "Kopyalar",
  usageOfLimit: (used: string, limit: string): string => `${used} / ${limit}`,
  ownUsage: "Yüklediklerin ve özel mesaj dosyaların",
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
  error: (code: string): string => commandErrorMessage("tr", code, "settings.error"),
};
