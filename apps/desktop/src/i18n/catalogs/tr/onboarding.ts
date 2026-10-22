import { commandErrorMessage } from "../../commandErrors";
import type { PairingFailure } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";



export const onboardingMessages: MessageCatalog["onboarding"] = {
  refreshPairing: "Yenile",
  pairingRefreshed: "Yeni bir eşleştirme kodu oluşturuldu.",
  pairingOldCodeEnded: "Eskisi artık çalışmaz.",
  progressLabel: "Kurulum adımları",
  stepChatMode: "Sohbet modu",
  stepConnectionPrivacy: "Bağlantı",
  stepExperience: "Tema",
  stepAccount: "Hesap",
  stepPassword: "Parola",
  stepBackup: "Yedek",
  stepProfile: "Profil",
  stepReady: "Hazır",
  stepImport: "İçe aktar",
  stepPair: "Eşleştir",
  experienceTitle: "Temanı seç",
  experienceSubtitle:
    "Temanı sonra Ayarlar'dan değiştirebilirsin.",
  continue: "Devam et",
  welcomeTitle: "Yappers'a hoş geldin",
  welcomeLead: "Yeni bir hesap aç ya da hesabını bu cihaza getir.",
  backToExperience: "Temalara dön",
  createAccount: "Hesap oluştur",
  createTitle: "Yappers'ı ilk kez kullanıyorum",
  createDescription:
    "Hesap oluştur ve 12 kurtarma kelimeni sakla.",
  existingTitle: "Zaten Yappers kullanıyorum",
  existingDescription: "Hesabını bu cihaza getir.",
  importWithSeed: "Kurtarma kelimelerimle içe aktar",
  pairThisDevice: "Bu cihazı başka bir cihazla eşleştir",
  preparing: "Hazırlanıyor",
  entryFailed: "Olmadı",
  backupTitle: "Kurtarma kelimelerin",
  backupWarningTitle: "Bu kelimeleri bilen herkes hesabını ele geçirebilir",
  backupWarningBody:
    "Hesabının tek yedeği bunlar. Bir kâğıda yaz ve güvenli bir yerde sakla.",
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
  backupResumeFailed: "Kurtarma kelimelerin yeniden açılamadı",
  importTitle: "Kurtarma kelimeleriyle içe aktar",
  importSecurityNote:
    "Hesabını ve hesap yönetimini geri getirir. Mesaj geçmişi kelimelerde yoktur.",
  importSpacesNote:
    "Space'lerin, diğer cihazlarınla eşitlendikçe geri gelir. Hiçbiri çevrimiçi değilse Space'in bir üyesinden aldığın davet bağlantısını aç.",
  seedWordLabel: (position: number) => `${position}. kelime`,
  seedPasteHint: "Tüm kelimeleri yapıştır ya da tek tek yaz.",
  seedWordCount: (count: number) => `12 ya da 24 kelimeden ${count}`,
  seedWordCountRequirement: "12 ya da 24 İngilizce kurtarma kelimesi gir.",
  seedWordStructureRequirement:
    "Rakam ya da noktalama olmadan İngilizce kelimeler kullan.",
  showSeedWords: "Kelimeleri göster",
  clearSeedWords: "Temizle",
  clearSeedConfirmTitle: "Yazılan kelimeler temizlensin mi?",
  clearSeedConfirmBody: "Bu ekranda yazdığın bütün kelimeler silinir.",
  clearSeedConfirmAction: "Kelimeleri temizle",
  leaveImportConfirmTitle: "Geri dönüp kelimeler temizlensin mi?",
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
    "Aynı adı başkası da kullanabilir; adın arkadaş olmadan da görünebilir. Hakkında ve durum yalnızca arkadaşlarınla paylaşılır. Durum, çevrimiçi olduğun anlamına gelmez.",
  saveProfile: "Profili kaydet",
  finalizationTitle: "Yappers'ın hazır",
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
  pairDeviceHeading: "Bu cihazı eşleştir",
  pairDeviceDetail:
    "Bu kodu hesabının açık olduğu bir cihazla tara, sonra orada onayla.",
  pairingQrCode: "Cihaz eşleştirme QR kodu",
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
  waitingForNewState: "Diğer cihazın yanıt vermesi bekleniyor.",
  accountSyncing: "Diğer cihazınla eşitleniyor",
  accountSyncingDetail: "Profilin, arkadaşların ve hesap verilerin diğer cihazından geliyor.",
  devicePreparing: "Kuruluyor",
  devicePreparingDetail: "Bu cihazın anahtarları hazırlanıyor.",
  pairingCancelling: "Eşleştirme iptal ediliyor",
  pairingCancellingDetail: "Bu eşleştirme temizleniyor.",
  pairingInterrupted: "Eşleştirme yarıda kaldı",
  pairingDiscardDetail: "Baştan başlamadan önce yarım kalan eşleştirmeyi sil.",
  discardPairing: "Eşleştirmeyi sil",
  retryPairingDiscard: "Tekrar dene",
  resumeSync: "Eşitlemeye devam et",
  historyUnavailable: "Hesap geçmişini almak için diğer cihazlarından birini aç.",
  syncCanResume: "Yarım kalan eşitleme kaldığı yerden devam edebilir.",
  resume: "Devam et",
  retry: "Tekrar dene",
  diagnosticCode: (code: string) => `Hata kodu: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Eşleştirme zaman aşımına uğradı";
      case "source_unavailable":
        return "Diğer cihaz bulunamadı";
      case "device_limit":
        return "Hesabın cihaz sınırına ulaştı";
      case "interrupted":
        return "Eşleştirme yarıda kaldı";
      case "failed":
        return "Eşleştirme tamamlanamadı";
    }
  },
  failureDetail: (reason: PairingFailure): string => commandErrorMessage("tr", "pairing_" + reason, "onboarding.failureDetail"),
  error: (code: string): string => commandErrorMessage("tr", code, "onboarding.error"),
};
