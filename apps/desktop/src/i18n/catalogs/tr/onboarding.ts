import type { PairingFailure } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const onboardingMessages: MessageCatalog["onboarding"] = {
  progressLabel: "Kurulum adımları",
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
    "Aynı Yappers'ı görmenin altı yolu. Bunu istediğin zaman Ayarlar'dan değiştirebilirsin.",
  continue: "Devam et",
  mobilePasswordLead: "Bu platformda cihazın anahtarlarını korumak için parola gerekir.",
  mobilePasswordLater:
    "Bu parolayı Ayarlar'dan yönetmek için yerel güvenli depolama desteği gerekir.",
  welcomeTitle: "Yappers'a hoş geldin",
  welcomeLead: "Yeni bir hesap başlat ya da zaten olan hesabını bu cihaza getir.",
  backToExperience: "Deneyimlere dön",
  createAccount: "Hesap oluştur",
  createTitle: "Yappers'ı ilk kez kullanıyorum",
  createDescription:
    "Bu cihazda yeni bir kimlikle başla. Sonra 12 kurtarma kelimesini yazıp saklayacaksın.",
  existingTitle: "Zaten Yappers kullanıyorum",
  existingDescription: "Hesabını bu cihaza getir.",
  importWithSeed: "Kurtarma kelimelerimle içe aktar",
  pairThisDevice: "Bu cihazı başka bir cihazla eşleştir",
  preparing: "Hazırlanıyor",
  entryFailed: "Bu işe yaramadı",
  backupTitle: "Kurtarma kelimelerin",
  backupWarningTitle: "Bu kelimelere sahip olan herkes hesabını ele geçirebilir",
  backupWarningBody:
    "Hesabın için tek yönetici yedeği bunlardır. Bir kâğıda yaz ve çevrimdışı sakla.",
  seedWords: "Kurtarma kelimeleri",
  hideWords: "Kelimeleri gizle",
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
    "İçe aktarma, bu cihazda kimliği ve kök yönetici yetkisini geri yükler. Hesap geçmişi için yine de mevcut bir cihaz veya yedek gerekir.",
  importSpacesNote:
    "Space'lerin, diğer cihazların eşitlendikçe geri gelir. Hiçbiri çevrimiçi değilse, bir Space'i geri almak için o Space'in herhangi bir üyesinden aldığın davet bağlantısını aç.",
  seedWordLabel: (position: number) => `${position}. kelime`,
  seedPasteHint: "Tam bir ifadeyi yapıştır ya da her kelimeyi ayrı yaz.",
  seedWordCount: (count: number) => `12 veya 24 kelimeden ${count}`,
  seedWordCountRequirement: "Tam olarak 12 veya 24 İngilizce BIP39 kelimesi gir.",
  seedWordStructureRequirement:
    "Rakam veya noktalama işareti içermeyen İngilizce kelimeler kullan.",
  showSeedWords: "Kelimeleri göster",
  clearSeedWords: "Temizle",
  clearSeedConfirmTitle: "Yazılan kelimeler temizlensin mi?",
  clearSeedConfirmBody: "Bu ekranda yazdığın bütün kelimeler silinir.",
  clearSeedConfirmAction: "Kelimeleri temizle",
  leaveImportConfirmTitle: "Geri dönüp kelimeler temizlensin mi?",
  leaveImportConfirmBody: "Bu ekranda yazdığın bütün kelimeler, ekrandan çıkınca silinir.",
  leaveImportConfirmAction: "Geri dön",
  importing: "İçe aktarılıyor",
  import: "İçe aktar",
  profileSetupTitle: "Profilini oluştur",
  profileSetupOptional:
    "Şimdilik isteğe bağlı. Atlayıp profilini daha sonra düzenleyebilirsin.",
  profilePreviewName: "Görünen adın",
  displayName: "Görünen ad",
  displayNamePlaceholder: "Adın ya da bir takma ad",
  displayNameHelp: "Eklediğin kişiler bu adı görür. Sonra değiştirebilirsin.",
  displayNameCount: (count: number, limit: number) => `${count}/${limit}`,
  about: "Hakkında",
  aboutPlaceholder: "Kendin hakkında bir satır",
  aboutHelp: "İsteğe bağlı. Kabul ettiğin kişiler görür.",
  profileStatus: "Profil durumu",
  profileStatusPlaceholder: "Müsait, meşgul ya da kendi durumun",
  profileStatusHelp: "Birini seç ya da kendin yaz, en fazla 15 karakter.",
  profileStatusOptions: "Profil durumu seçeneklerini aç",
  profileStatusTemplates: ["Müsait", "Meşgul", "Odaklanıyor", "Uzakta"],
  profileStatusSuggested: "Önerilen",
  profileStatusCustom: "Özel",
  profileStatusClear: "Durumu temizle",
  profileStatusUseCustom: (value: string) => `"${value}" kullan`,
  profileStatusOptionCount: (count: number) => `${count} seçenek mevcut`,
  profileStatusChooseCustom: "Kaydetmeden önce özel durumu listeden seç.",
  profileStatusCount: (count: number, limit: number) => `${count} / ${limit} karakter`,
  profilePrivacy:
    "Görünen adlar global olarak benzersiz değildir ve arkadaşlık öncesinde görünebilir. Hakkında ve durum, kabul edilmiş kişilerle paylaşılır. Durum, canlı çevrimiçi bilgisi değildir.",
  skipProfile: "Şimdilik atla",
  saveProfile: "Profili kaydet",
  savingProfile: "Profil kaydediliyor",
  finalizationTitle: "Yappers'ın hazır",
  finalizationDetail: "Bu cihazın geçerli durumundan kontrol edildi.",
  finalizationIdentity: "Kimlik",
  finalizationIdentityReady: "Hesap kimliği hazır",
  finalizationDevice: "Bu cihaz",
  finalizationDeviceSecured: "Cihaz yetkisi kuruldu",
  finalizationDeviceAttention: "Yerel cihaz durumu ilgi bekliyor",
  finalizationStorage: "Yerel depolama",
  finalizationStorageReady: "Depo hazır",
  finalizationStorageDegraded: "İçerik deposu bozulmuş durumda",
  finalizationStorageUnavailable: "Depo kullanılamıyor",
  finalizationNetwork: "Ağ",
  finalizationNetworkUnconfigured: "Ağ yapılandırılmamış",
  finalizationNetworkWaiting: "Ağ, hesabı bekliyor",
  finalizationNetworkStarting: "Ağ başlatılıyor",
  finalizationNetworkReady: "Ağ hazır",
  finalizationNetworkError: "Ağ bir hata bildirdi",
  finalizationNetworkStopped: "Ağ durduruldu",
  finalizationNetworkNonBlocking: "Yappers çevrimdışı çalışır, bu yüzden ağ bu adımı bekletmez.",
  finalizationPreparing: "Hesabın açılıyor…",
  finalizationContinue: "Yappers'a gir",
  handoffFrom: "Hoş geldin",
  handoffTo: "Ana sayfa",
  pairDeviceHeading: "Bu cihazı eşleştir",
  pairDeviceDetail:
    "Bu kodu hesabının zaten açık olduğu bir cihazdan tara, sonra orada onayla.",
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
        return "Eşleştirme kodunun süresi bir dakikadan kısa sürede doluyor.";
      case "thirty_seconds":
        return "Eşleştirme kodunun süresi 30 saniyeden kısa sürede doluyor.";
      case "ten_seconds":
        return "Eşleştirme kodunun süresi 10 saniyeden kısa sürede doluyor.";
      case "expired":
        return "Eşleştirme kodunun süresi doldu.";
    }
  },
  codeExpired: "Bu kodun süresi doldu",
  waitingForNewState: "Diğer cihazın yanıt vermesi bekleniyor.",
  accountSyncing: "Diğer cihazına yetişiliyor",
  accountSyncingDetail: "Profilin, arkadaşların ve hesap verilerin diğer cihazından geliyor.",
  devicePreparing: "Kuruluyor",
  devicePreparingDetail: "Bu cihaz için anahtarlar güvenli şekilde kuruluyor.",
  pairingCancelling: "Eşleştirme iptal ediliyor",
  pairingCancellingDetail: "Bu eşleştirme temizleniyor.",
  pairingInterrupted: "Eşleştirme kesintiye uğradı",
  pairingDiscardDetail: "Tekrar başlamadan önce bu tamamlanmamış eşleştirmeyi at.",
  discardPairing: "Eşleştirmeyi at",
  retryPairingDiscard: "Temizlemeyi tekrar dene",
  resumeSync: "Eşitlemeye devam et",
  historyUnavailable: "Hesap geçmişini almak için diğer cihazlarından birini çevrimiçi yap.",
  syncCanResume: "Kesintiye uğrayan eşitleme, güvenli kontrol noktasından devam edebilir.",
  resume: "Devam et",
  retry: "Tekrar dene",
  diagnosticCode: (code: string) => `Tanı kodu: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Eşleştirme zaman aşımına uğradı";
      case "source_unavailable":
        return "Diğer cihaz bulunamadı";
      case "device_limit":
        return "Hesabın cihaz sınırına ulaştı";
      case "interrupted":
        return "Eşleştirme kesintiye uğradı";
      case "failed":
        return "Eşleştirme tamamlanamadı";
    }
  },
  failureDetail: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Yeni bir kodla tekrar dene.";
      case "source_unavailable":
        return "Hesabının açık olduğu bir cihazı çevrimiçi tut ve tekrar dene.";
      case "device_limit":
        return "Diğer cihazlarından birinde bir cihazı kaldır, sonra tekrar dene.";
      case "interrupted":
        return "Bağlantı kesildi. Güvenle yeniden başlayabilirsin.";
      case "failed":
        return "Bağlantıyı kontrol et ve tekrar dene.";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "invalid_seed_phrase":
        return "Bu kurtarma kelimeleri geçerli değil.";
      case "seed_input_too_long":
        return "Yapıştırılan metin çok uzun.";
      case "backup_input_invalid":
      case "backup_verification_failed":
        return "İstenen kelimeler eşleşmedi.";
      case "backup_not_pending":
        return "Bu yedekleme adımı artık beklemede değil.";
      case "backup_resume_failed":
        return "Kurtarma kelimeleri yeniden açılamadı.";
      case "backup_response_invalid":
        return "Yedek kontrolü güvenli şekilde açılamadı.";
      case "invalid_display_name":
        return "Bir görünen ad gir.";
      case "display_name_too_long":
        return "Görünen ad çok uzun.";
      case "profile_text_too_long":
        return "Profil metni çok uzun.";
      case "invalid_profile_status":
        return "Profil durumu satır sonu veya kontrol karakteri içeremez.";
      case "profile_status_too_long":
        return "Profil durumu en fazla 15 karakter olabilir.";
      case "profile_status_uncommitted":
        return "Kaydetmeden önce özel durumu listeden seç.";
      case "profile_refresh_pending":
        return "Profil kaydedilmiş olabilir, ancak geçerli görünümü yenilenmedi.";
      case "account_exists":
        return "Bu cihazda zaten bir hesap var.";
      case "pairing_in_progress":
        return "Eşleştirme zaten sürüyor.";
      case "pairing_recovery_required":
        return "Önce kesintiye uğrayan eşitlemeye devam et.";
      case "pairing_not_active":
        return "Eşleştirme artık etkin değil.";
      case "pairing_start_failed":
        return "Eşleştirme başlatılamadı.";
      default:
        return "Hesap hazırlanamadı.";
    }
  },
};
