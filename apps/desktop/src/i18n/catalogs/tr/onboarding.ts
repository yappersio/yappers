import type { PairingFailure } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const onboardingMessages: MessageCatalog["onboarding"] = {
  account: "Hub hesabın",
  startFresh: "Yeni bir kimlikle başla",
  useExistingAccount: "Mevcut bir kimliği getir",
  createAccount: "Yeni hesap oluştur",
  preparing: "Hazırlanıyor",
  importWithSeed: "Tohumla içe aktar",
  pairThisDevice: "Bu cihazı eşleştir",
  importAccount: "Hesabı içe aktar",
  importSecurityNote:
    "İçe aktarma, bu cihazda kimliği ve kök yönetici yetkisini geri yükler. Hesap geçmişi için yine de mevcut bir cihaz veya yedek gerekir.",
  seedWords: "Kurtarma kelimeleri",
  seedWordLabel: (position: number) => `${position}. Kelime`,
  seedPasteHint: "Tam bir ifadeyi yapıştır veya her kelimeyi ayrı ayrı düzenle.",
  seedWordCount: (count: number) => `12 veya 24 kelimeden ${count}`,
  seedWordCountRequirement: "Tam olarak 12 veya 24 İngilizce BIP39 kelimesi gir.",
  seedWordStructureRequirement:
    "Rakam veya noktalama işareti içermeyen İngilizce kelimeler kullan.",
  clearSeedWords: "Tümünü temizle",
  hideSeedWords: "Kurtarma kelimelerini gizle",
  showSeedWords: "Kurtarma kelimelerini göster",
  hide: "Gizle",
  show: "Göster",
  importing: "İçe aktarılıyor",
  import: "İçe aktar",
  backupSeedWords: "Kurtarma kelimelerini yedekle",
  backupSecurityNote: "Bu kelimeler hesabın için tek yönetici yedeğidir.",
  backedUp: "Yedekledim",
  returnToWords: "Kurtarma kelimelerine dön",
  verifyBackup: "Yedeğini doğrula",
  wordPosition: (position: number) => `${position}. Kelime`,
  wordsDidNotMatch: "Kelimeler eşleşmedi.",
  verifying: "Doğrulanıyor",
  verifyAndContinue: "Doğrula ve devam et",
  profileSetupTitle: "Profilini oluştur",
  profileSetupOptional:
    "Bu oluşturma oturumu için isteğe bağlıdır. Şimdi atlayıp daha sonra düzenleyebilirsin.",
  profilePreviewName: "Görünen adın",
  displayName: "Görünen ad",
  about: "Hakkında",
  profileStatus: "Profil durumu",
  profileStatusOptions: "Profil durumu seçeneklerini aç",
  profileStatusTemplates: ["Müsait", "Meşgul", "Odaklanıyor", "Uzakta"],
  profileStatusSuggested: "Önerilen",
  profileStatusCustom: "Özel",
  profileStatusClear: "Durumu temizle",
  profileStatusUseCustom: (value: string) => `"${value}" kullan`,
  profileStatusOptionCount: (count: number) => `${count} seçenek mevcut`,
  profileStatusChooseCustom:
    "Kaydetmeden önce özel durumu listeden seç.",
  profileStatusCount: (count: number, limit: number) =>
    `${limit} karakterden ${count}`,
  profilePrivacy:
    "Görünen adlar global olarak benzersiz değildir ve arkadaşlık öncesinde görünebilir. Hakkında ve durum, kabul edilmiş kişilerle paylaşılır. Durum, canlı çevrimiçi bilgisi değildir.",
  skipProfile: "Şimdilik atla",
  saveProfile: "Profili kaydet",
  savingProfile: "Profil kaydediliyor",
  finalizationTitle: "Hub'ın hazır",
  finalizationDetail: "Geçerli yerel durumdan doğrulandı.",
  finalizationIdentity: "Kimlik",
  finalizationIdentityReady: "Hesap kimliği hazır",
  finalizationDevice: "Bu cihaz",
  finalizationDeviceSecured: "Cihaz yetkisi kuruldu",
  finalizationDeviceAttention: "Yerel cihaz durumu ilgi bekliyor",
  finalizationStorage: "Yerel depolama",
  finalizationStorageReady: "Depo hazır",
  finalizationStorageDegraded: "İçerik deposu bozulmuş durumda",
  finalizationStorageUnavailable: "Depo kullanılamıyor",
  finalizationNetwork: "Yerel ağ",
  finalizationNetworkUnconfigured: "Ağ yapılandırılmamış",
  finalizationNetworkWaiting: "Ağ, hesabı bekliyor",
  finalizationNetworkStarting: "Ağ başlatılıyor",
  finalizationNetworkReady: "Ağ hazır",
  finalizationNetworkError: "Ağ bir hata bildirdi",
  finalizationNetworkStopped: "Ağ durduruldu",
  finalizationNetworkNonBlocking:
    "Ağ durumu, çevrimdışı çalışabilen bu hesabı engellemez.",
  finalizationPreparing: "Çalışma alanı hazırlanıyor",
  finalizationContinue: "Hub'a gir",
  accountSyncing: "Hesap senkronize ediliyor",
  accountSyncingDetail:
    "Profilin, arkadaşların ve hesap verilerin önceki cihazlarından alınıyor.",
  devicePreparing: "Cihaz hazırlanıyor",
  devicePreparingDetail: "Bu cihaz için anahtarlar güvenli şekilde kuruluyor.",
  pairingCancelling: "Eşleştirme iptal ediliyor",
  pairingInterrupted: "Eşleştirme kesintiye uğradı",
  pairingDiscardDetail:
    "Tekrar başlamadan önce bu tamamlanmamış eşleştirmeyi at.",
  discardPairing: "Eşleştirmeyi at",
  retryPairingDiscard: "Temizlemeyi tekrar dene",
  pairingCancellingDetail: "Bu eşleştirme temizleniyor.",
  resumeSync: "Senkronizasyona devam et",
  resumingSync: "Senkronizasyona devam ediliyor",
  historyUnavailable:
    "Hesap geçmişini almak için önceki cihazlarından birini çevrimiçi yap.",
  syncCanResume:
    "Kesintiye uğrayan senkronizasyon, güvenli kontrol noktasından devam edebilir.",
  retrySync: "Senkronizasyonu tekrar dene",
  pairDeviceHeading: "Bu cihazı eşleştir",
  pairDeviceDetail:
    "Bu QR kodunu, hesabının zaten açık olduğu bir cihazdan onayla.",
  pairingQrCode: "Cihaz eşleştirme QR kodu",
  copyPairingCode: "Eşleştirme kodunu kopyala",
  pairingCodeCopied: "Eşleştirme kodu kopyalandı",
  pairingCodeCopyFailed: "Eşleştirme kodu kopyalanamadı.",
  pairingExpiryAnnouncement: (
    threshold: "one_minute" | "thirty_seconds" | "ten_seconds" | "expired",
  ): string => {
    switch (threshold) {
      case "one_minute":
        return "Eşleştirme kodunun süresi bir dakikadan az bir sürede doluyor.";
      case "thirty_seconds":
        return "Eşleştirme kodunun süresi 30 saniyeden az bir sürede doluyor.";
      case "ten_seconds":
        return "Eşleştirme kodunun süresi 10 saniyeden az bir sürede doluyor.";
      case "expired":
        return "Eşleştirme kodunun süresi doldu.";
    }
  },
  codeExpired: "Kodun süresi doldu",
  waitingForNewState: "Yeni durum bekleniyor",
  timeRemaining: (countdown: string) => `${countdown} kaldı`,
  cancelling: "İptal ediliyor",
  diagnosticCode: (code: string) => `Tanı kodu: ${code}`,
  failureTitle: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Eşleştirme zaman aşımına uğradı";
      case "source_unavailable":
        return "Diğer cihaz bulunamadı";
      case "interrupted":
        return "Eşleştirme kesintiye uğradı";
      case "failed":
        return "Eşleştirme tamamlanamadı";
    }
  },
  failureDetail: (reason: PairingFailure): string => {
    switch (reason) {
      case "timed_out":
        return "Yeni bir QR koduyla tekrar dene.";
      case "source_unavailable":
        return "Hesabının bulunduğu bir cihazı çevrimiçi tut ve tekrar dene.";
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
        return "Kurtarma kelimeleri geçersiz.";
      case "seed_input_too_long":
        return "Tohum girişi çok uzun.";
      case "backup_input_invalid":
      case "backup_verification_failed":
        return "İstenen kelimeler eşleşmedi.";
      case "backup_not_pending":
        return "Bu yedekleme adımı artık beklemede değil.";
      case "backup_resume_failed":
        return "Kurtarma kelimeleri yeniden açılamadı.";
      case "backup_response_invalid":
        return "Yedekleme sınaması güvenli şekilde açılamadı.";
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
        return "Önce kesintiye uğrayan senkronizasyona devam et.";
      case "pairing_not_active":
        return "Eşleştirme artık etkin değil.";
      case "pairing_start_failed":
        return "Eşleştirme başlatılamadı.";
      default:
        return "Hesap hazırlanamadı.";
    }
  },
};
