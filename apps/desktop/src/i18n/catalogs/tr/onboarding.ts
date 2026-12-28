import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";



export const onboardingMessages: MessageCatalog["onboarding"] = {
  refreshPairing: "Yenile",
  pairingRefreshed: "Yeni bir eşleştirme kodu oluşturuldu.",
  pairingOldCodeEnded: "Eskisi artık çalışmaz.",
  progressLabel: "Kurulum adımları",
  stepChatMode: "Sohbet modu",
  stepPermissions: "İzinler",
  stepConnectionPrivacy: "Bağlantı",
  stepExperience: "Deneyim",
  stepAccount: "Hesap",
  stepPassword: "Parola",
  stepBackup: "Yedek",
  stepProfile: "Profil",
  stepReady: "Hazır",
  stepImport: "İçe aktar",
  stepPair: "Eşleştir",
  experienceTitle: "Deneyimini seç",
  experienceSubtitle:
    "Deneyimini sonra Ayarlar'dan değiştirebilirsin.",
  continue: "Devam et",
  permissionsTitle: "Mikrofona ve bildirimlere izin ver",
  permissionsLead: "Aramalar ve sesli odalar mikrofon ister, yeni mesajlar bildirimle gelir. İkisini de sonra Ayarlar'dan değiştirebilirsin.",
  permissionMicrophone: "Mikrofon",
  permissionMicrophoneHint: "Aramalar ve sesli odalar için",
  permissionNotifications: "Bildirimler",
  permissionNotificationsHint: "Yappers kapalıyken gelen mesajlar için",
  permissionFullScreen: "Kilit ekranında aramalar",
  permissionFullScreenHint: "Aramaların kilit ekranında görünmesini sağlar",
  permissionAllow: "İzin ver",
  permissionAllowed: "İzin verildi",
  permissionOpenSettings: "Ayarları aç",
  welcomeTitle: "Yappers'a hoş geldin",
  welcomeLead: "Yeni bir hesap aç ya da hesabını bu cihaza getir.",
  backToExperience: "Deneyimlere dön",
  createAccount: "Hesap oluştur",
  createTitle: "Yappers'ta yeniyim",
  createDescription:
    "Hesap oluştur ve 12 kurtarma kelimeni sakla.",
  existingTitle: "Hesabım var",
  existingDescription: "Hesabını bu cihaza getir.",
  importWithSeed: "Kelimelerle içe aktar",
  pairThisDevice: "Başka cihazla eşleştir",
  preparing: "Hazırlanıyor",
  entryFailed: "Olmadı",
  backupTitle: "Kurtarma kelimelerin",
  backupWarningTitle: "Bu kelimeleri gizli tut",
  backupWarningBody:
    "Tek yedeğin bunlar; bilen herkes hesabını ele geçirebilir.",
  seedWords: "Kurtarma kelimeleri",
  hideWords: "Kelimeleri gizle",
  hideWordsShort: "Gizle",
  showWordsShort: "Göster",
  backedUp: "Yazdım",
  returnToWords: "Kelimelere dön",
  verifyTitle: "Yedeğini kontrol et",
  verifyDetail: "Listendeki bu sıralardaki kelimeleri yaz.",
  wordPosition: (position: number) => `${position}. kelime`,
  wordCheckPlaceholder: "Kelimeyi yaz",
  wordCheckHelp: "Her kelimeyi listende göründüğü gibi yaz.",
  showWord: "Kelimeyi göster",
  verifying: "Kontrol ediliyor",
  backupOpening: "Kurtarma kelimelerin açılıyor…",
  backupResumeFailed: "Kelimeler yeniden açılamadı",
  importTitle: "Kelimelerle içe aktar",
  importSecurityNote:
    "Hesabını ve yönetimini geri getirir. Mesajlar dahil değil.",
  importSpacesNote:
    "Space'ler diğer cihazların eşitlenince ya da bir üyenin davetiyle döner.",
  importSourceTitle: "Verilerin nerede?",
  importSourceLead:
    "Kelimeler hesabı geri getirir; mesajların, Space'lerin ve ayarların nereden geleceğini seç.",
  importSourceDevice: "Başka bir cihaz çevrimiçi",
  importSourceDeviceHint: "Bu hesaba zaten girmiş bir cihazdan eşitle.",
  importSourceFriend: "Güvenilir bir arkadaşında yedek var",
  importSourceFriendHint: "Hesabının şifreli kopyasını tutan arkadaşına sor.",
  importSourceFile: "Yedek dosyam var",
  importSourceFileHint: "Yappers'tan dışa aktardığın dosyayı aç.",
  importSourceEmpty: "Boş başla",
  importSourceEmptyHint: "Hesaba şimdi gir; cihazların ve bir arkadaşının kopyası sonra eşitlenir.",
  seedWordLabel: (position: number) => `${position}. kelime`,
  seedPasteHint: "Tüm kelimeleri yapıştır ya da tek tek yaz.",
  seedLengthLabel: "Kelime sayısı",
  seedLengthOption: (count: number) => `${count} kelime`,
  seedWordCount: (count: number) => `12 ya da 24 kelimeden ${count}`,
  seedWordCountRequirement: "12 ya da 24 İngilizce kurtarma kelimesi gir.",
  seedWordStructureRequirement:
    "Rakam ya da noktalama olmadan İngilizce kelimeler kullan.",
  showSeedWords: "Kelimeleri göster",
  clearSeedWords: "Temizle",
  clearSeedConfirmTitle: "Kelimeler temizlensin mi?",
  clearSeedConfirmBody: "Bu ekranda yazdığın bütün kelimeler silinir.",
  clearSeedConfirmAction: "Kelimeleri temizle",
  leaveImportConfirmTitle: "Geri dönülsün ve kelimeler silinsin mi?",
  leaveImportConfirmBody: "Ekrandan çıkarsan yazdığın bütün kelimeler silinir.",
  leaveImportConfirmAction: "Geri dön",
  importing: "İçe aktarılıyor",
  import: "İçe aktar",
  profileSetupTitle: "Profilini oluştur",
  profileSetupLead: "İnsanların göreceği adı ekle. Fotoğraf, Hakkında ve durum isteğe bağlı.",
  profilePreviewName: "Görünen adın",
  displayName: "Görünen ad",
  displayNamePlaceholder: "Adın ya da bir takma ad",
  displayNameHelp: "Eklediğin kişiler bu adı görür. Sonra değiştirebilirsin.",
  displayNameRequired: "Devam etmek için bir ad yaz.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "Hakkında",
  aboutPlaceholder: "Kendin hakkında bir satır",
  aboutHelp: "İsteğe bağlı. Arkadaşların görür.",
  profileStatus: "Profil durumu",
  profileStatusPlaceholder: "Müsait, meşgul ya da kendi durumun",
  profileStatusHelp: "Seç ya da kendin yaz, en fazla 15 karakter.",
  profileStatusOptions: "Profil durumu seçeneklerini aç",
  profileStatusTemplates: ["Müsait", "Meşgul", "Odaklanıyor", "Uzakta"],
  profileStatusSuggested: "Önerilen",
  profileStatusCustom: "Özel",
  profileStatusClear: "Durumu temizle",
  profileStatusUseCustom: (value: string) => `"${value}" kullan`,
  profileStatusOptionCount: (count: number) => `${count} seçenek`,
  profileStatusChooseCustom: "Kaydetmeden önce özel durumu listeden seç.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} karakter`,
  profilePrivacy:
    "Adın herkese görünebilir. Hakkında ve durumu yalnızca arkadaşların görür.",
  saveProfile: "Profili kaydet",
  finalizationTitle: "Yappers hazır",
  finalizationDetail: "Bu cihazda kontrol edildi.",
  finalizationIdentity: "Kimlik",
  finalizationIdentityReady: "Hesap kimliği hazır",
  finalizationDevice: "Bu cihaz",
  finalizationDeviceSecured: "Cihaz hazır",
  finalizationDeviceAttention: "Cihazda sorun var",
  finalizationStorage: "Yerel depolama",
  finalizationStorageReady: "Depo hazır",
  finalizationStorageDegraded: "Dosya deposunda sorun var",
  finalizationStorageUnavailable: "Depo kullanılamıyor",
  finalizationNetwork: "Ağ",
  finalizationNetworkUnconfigured: "Ağ kurulmadı",
  finalizationNetworkWaiting: "Ağ, hesabı bekliyor",
  finalizationNetworkStarting: "Ağ başlatılıyor",
  finalizationNetworkReady: "Ağ hazır",
  finalizationNetworkError: "Ağda sorun var",
  finalizationNetworkStopped: "Ağ durdu",
  finalizationNetworkNonBlocking: "Yappers çevrimdışı da çalışır; ağı beklemene gerek yok.",
  finalizationPreparing: "Hesabın açılıyor…",
  finalizationContinue: "Yappers'a gir",
  handoffFrom: "Hoş geldin",
  handoffTo: "Ana sayfa",
  deviceNameLabel: "Bu cihaza bir ad ver",
  pairDeviceHeading: "Bu cihazı eşleştir",
  pairDeviceDetail:
    "Diğer cihazında Cihazlar'ı aç ve Cihaz eşleştir'i seç. Telefon bu QR'ı tarar; bilgisayar kısa kodu yazar.",
  scanCodeStep: "Diğer cihazında bir kod göster (Cihazlar, Cihaz eşleştir, Bunun yerine kod göster), sonra onu tara ya da kısa kodunu buraya yaz.",
  codeConnectingStep: "Diğer cihazına koduyla ulaşılıyor. Kodu orada açık tut.",
  enterOtherCode: "Diğer cihazındaki kodu gir",
  enterOtherCodeHint: "Kısa kodu (XXXXX-XXXXX) ya da uzun kodu.",
  showCodeInstead: "Bunun yerine kod göster",
  reachingOtherDevice: "Diğer cihazına ulaşılıyor…",
  pairingQrCode: "Cihaz eşleştirme QR kodu",
  comparisonTitle: "Kelimeleri karşılaştır",
  comparisonJoinerStep: "Diğer cihazın dört kelime gösteriyor. Aynıysa devam et.",
  comparisonJoinerAccount: "Katılacağın hesap",
  comparisonNoName: "Ad belirlenmemiş",
  comparisonMatch: "Aynı",
  comparisonMismatch: "Farklı",
  comparisonJoinerConfirmed: "Şimdi diğer cihazında onayla.",
  comparisonWhy: "Kelimeler neden var?",
  comparisonWhyBody:
    "Kelimeler aynıysa iki cihaz birbiriyle konuşuyordur; kodunu kopyalayan biri araya giremez. Diğer cihazda kelime yoksa \"Farklı\"yı seç.",
  pairingCode: "Eşleştirme kodu",
  copyPairingCode: "Kopyala",
  pairingCodeCopied: "Kopyalandı",
  pairingCodeCopyFailed: "Eşleştirme kodu kopyalanamadı.",
  expiresIn: (countdown: string) => `${countdown} içinde sona eriyor`,
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "Eşleştirme kodunun süresi bir dakika içinde doluyor.";
      case "thirty_seconds":
        return "Eşleştirme kodunun süresi 30 saniye içinde doluyor.";
      case "ten_seconds":
        return "Eşleştirme kodunun süresi 10 saniye içinde doluyor.";
      case "expired":
        return "Eşleştirme kodunun süresi doldu.";
    }
  },
  codeExpired: "Bu kodun süresi doldu",
  accountSyncing: "Diğer cihazınla eşitleniyor",
  accountSyncingDetail: "Profilin ve arkadaşların diğer cihazından geliyor.",
  devicePreparing: "Kuruluyor",
  devicePreparingDetail: "Bu cihaz güvenle hazırlanıyor.",
  pairingCancelling: "Eşleştirme iptal ediliyor",
  pairingCancellingDetail: "Bu eşleştirme temizleniyor.",
  pairingInterrupted: "Eşleştirme yarıda kaldı",
  pairingDiscardDetail: "Baştan başlamadan önce yarım kalan eşleştirmeyi sil.",
  discardPairing: "Eşleştirmeyi sil",
  retryPairingDiscard: "Tekrar dene",
  pauseSync: "Eşitlemeyi duraklat",
  resumeSync: "Eşitlemeye devam et",
  historyUnavailable: "Hesap geçmişini almak için diğer cihazlarından birini çevrimiçi yap.",
  pairingApprovalReceived: "Onay alındı. Diğer cihazını açık tut ve eşitlemeye buradan devam et.",
  pairingApprovalUnconfirmed: "Onay bu cihaza henüz ulaşmadı. Diğer cihaz onayladıysa devam et, onaylamadıysa kuruluma dönüp yeniden eşleştir.",
  pairingReturnTitle: "Kuruluma dönülsün mü?",
  pairingReturnDetail: "Bu cihazdaki tamamlanmamış eşleştirme ve anahtarları silinecek. Diğer cihazlarındaki veriler korunacak. Bu cihaz hâlâ listede görünüyorsa tekrar eşleştirmeden önce listeden kaldır.",
  pairingReturnToSetup: "Kuruluma dön",
  syncCanResume: "Yarım kalan eşitleme kaldığı yerden devam edebilir.",
  resume: "Devam et",
  retry: "Tekrar dene",
  diagnosticCode: (code: string) => `Hata kodu: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Eşleştirme süresi doldu";
      case "source_unavailable":
        return "Diğer cihaz bulunamadı";
      case "device_limit":
        return "Cihaz sınırına ulaşıldı";
      case "words_mismatch":
      case "words_rejected":
      case "words_timed_out":
      case "invitation_ended":
      case "invitation_expired":
      case "invitation_unreachable":
        return "Eşleştirme durduruldu";
      case "keystore_unavailable":
        return "Bu cihaz anahtarlarını saklayamıyor";
      case "interrupted":
        return "Eşleştirme yarıda kaldı";
      case "withdrawn":
        return "Eşleştirme onayı geri çekildi";
      case "sync_refused":
        return "Eşitleme tamamlanmadı";
      case "failed":
        return "Eşleştirme tamamlanamadı";
    }
  },
  failureDetail: (reason: PairingFailure): string =>
    reason === "withdrawn"
      ? "Diğer cihazın, bu cihazın kaldırıldığını veya eşleştirme onayının geri çekildiğini bildiriyor. Yeniden eşleştirmek için kuruluma dön."
      : reason === "sync_refused"
        ? "Hesabının bir kısmı eşitlenmedi. İki cihazda da Yappers'ın son sürümü açıkken devam et."
        : commandErrorMessage("tr", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("tr", code, "onboarding.error"),
};
