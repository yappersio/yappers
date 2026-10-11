import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const deviceMessages: MessageCatalog["devices"] = {
  thisDeviceRevokedShort: "Cihaz iptal edildi",
  thisDeviceRevoked: "Bu cihazın yetkisi iptal edildi",
  thisDeviceRevokedDetail: "Bu cihazın artık ağa bağlanma veya görüşme yapma yetkisi yok. Yerel hesap verileriniz burada duruyor; erişimi yeniden kazanmak için yetkili başka bir cihazı veya kurtarma kelimelerinizi kullanın.",
  title: "Cihazlar",
  adminState: "Yönetici erişimi",
  fieldTitle: "Cihaz haritası",
  fieldDescription: "Cihazlarının haritası.",
  archiveTitle: "Kaldırılan cihazlar",
  connectedTitle: "Bağlı kişiler",
  connectedDescription: "Bu cihazın şu anda açık tuttuğu canlı bağlantılar.",
  connectedRefresh: "Bağlantıları yenile",
  connectedLoading: "Bağlantılar yükleniyor…",
  connectedUpdating: "Bağlantılar yenileniyor…",
  connectedUnavailable: "Canlı bağlantı bilgileri henüz kullanılamıyor.",
  connectedUnavailableHint: "Yerel ağ servisi hazır olduğunda tekrar dene.",
  connectedReadFailed: "Bağlantılar yenilenemedi",
  connectedRetryHint: "Güncel bağlantıları okumak için tekrar dene.",
  connectedEmpty: "Bu cihazın şu anda canlı bir kişi bağlantısı yok.",
  connectedPartial: "Bu okumada bazı bağlantılar eksik olabilir.",
  connectedCaptured: "Son okuma",
  connectedCount: (count: number, partial: boolean) => `${partial ? "En az " : ""}${count} bağlı kişi`,
  connectedUnknownPeer: (prefix: string) => `Bağlantı ${prefix}`,
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Doğrudan" : path === "relayed" ? "Aktarmalı" : "Yol bilinmiyor",
  connectedHeldPath: (path: string) => `Bağlı · ${path}`,
  connectedConnections: (count: number) => `${count} bağlantı`,
  connectedRtt: (ms: number) => `En kısa gidiş dönüş: ${ms < 1 ? "<1" : ms} ms`,
  ledgerTitle: "Cihazların",
  ledgerDescription: "Önce bu cihaz, sonra diğer cihazların.",
  deviceCap: (active: number, limit: number) => `${limit} cihazdan ${active}`,
  securityNotesTitle: "Güvenlik notları",
  rootSeedNote:
    "Kurtarma kelimelerin hesabını denetler. Eşleştirdiğin hiçbir cihaza gönderilmez.",
  pairingNote:
    "Eşleştirme hesabına bir cihaz ekler. Hazır olmadan önce biraz yetişmesi gerekebilir.",
  revocationNote:
    "Bir cihazı kaldırmak, onun hesabındaki oturumunu kapatır. Cihazda zaten bulunan bilgileri silemez.",
  emptyTitle: "Bu cihaz listede yok",
  emptyDescription:
    "Hesabının cihaz listesinde bu cihaz görünmüyor. Biraz sonra tekrar dene.",
  unavailableTitle: "Cihazlar henüz kullanılamıyor",
  unavailableDescription:
    "Hesabın cihaz listesini henüz yüklemedi. Tekrar dene.",
  onlyThisDeviceTitle: "Şimdilik sadece bu cihaz",
  onlyThisDeviceDescription:
    "Yappers'ı bilgisayarların arasında senkronize etmek için başka bir cihaz eşleştir.",
  activeCount: (count: number) => `${count} oturum açık`,
  pendingCount: (count: number) => `${count} eşleştirme tamamlanmadı`,
  inactiveCount: (count: number) => `${count} pasif`,
  conflictCount: (count: number) => `${count} ilgi bekliyor`,
  revokedCount: (count: number) => `${count} kaldırıldı`,
  openDetails: (name: string) => `${name} ayrıntılarını aç`,
  inspectorTitle: "Cihaz ayrıntıları",
  closeDetails: "Cihaz ayrıntılarını kapat",
  connectionOnline: "Çevrimiçi",
  connectionOffline: "Çevrimdışı",
  connectionUnknown: "Bağlantı bilinmiyor",
  statusLabel: "Durum",
  nameLabel: "Ad",
  platformLabel: "Platform",
  addedLabel: "Eklenme",
  platform: (platform: string): string => {
    switch (platform) {
      case "windows":
        return "Windows";
      case "macos":
        return "macOS";
      case "linux":
        return "Linux";
      case "android":
        return "Android";
      case "ios":
        return "iOS";
      default:
        return platform;
    }
  },
  deviceId: "Cihaz kimliği",
  keyVersion: "Anahtar sürümü",
  endpoint: "Uç nokta kimliği",
  endpointNotProjected: "Mevcut değil",
  copyDeviceId: "Cihaz kimliğini kopyala",
  copyEndpointId: "Uç nokta kimliğini kopyala",
  copyManifestId: "Manifest kimliğini kopyala",
  deviceIdCopied: "Cihaz kimliği kopyalandı.",
  deviceIdCopyFailed: "Cihaz kimliği kopyalanamadı.",
  endpointIdCopied: "Uç nokta kimliği kopyalandı.",
  endpointIdCopyFailed: "Uç nokta kimliği kopyalanamadı.",
  manifestCopied: "Manifest kimliği kopyalandı.",
  manifestCopyFailed: "Manifest kimliği kopyalanamadı.",
  technicalDetails: "Teknik ayrıntılar",
  manifestId: "Geçerli manifest kimliği",
  revokeExplanation:
    "Cihazı kaldırmak, bu cihazın hesabındaki oturumunu kapatır. Yeni mesajları okuyamaz ve senin adına işlem yapamaz.",
  revokeLocalNote: "Bu cihazı kullandığın için buradan kaldırılamaz.",
  revokedNote: "Bu cihazın hesabındaki oturumu kapatıldı.",
  revokeNeedsAdminNote:
    "Cihaz kaldırmak için önce bu cihazda yöneticiliği etkinleştir.",
  revokeUnavailableNote: "Bu cihaz şu an kaldırılamaz.",
  removedTitle: "Cihaz bulunamadı",
  removedDescription: "Bu cihaz artık hesabının cihaz listesinde yok.",
  detailHelp:
    "Cihazlarından birini gösterir. Kaldırmak, onun hesabındaki oturumunu kapatır.",
  pairingAuthorityExplanation:
    "Onaylamak, yeni cihazı hesabına ekler. Kurtarma kelimelerin ona gönderilmez ve hazır olmadan önce biraz yetişmesi gerekebilir.",
  pairingApproved: "Cihaz onaylandı",
  pairingApprovedDetail: (shortDeviceId: string) =>
    `${shortDeviceId} cihazı hesabına eklendi. Hazır olmadan önce biraz yetişmesi gerekebilir.`,
  adminSeedExplanation:
    "Kurtarma kelimelerin, bu cihazın hesabındaki cihazları yönetmesini sağlar. Yalnızca bu formda durur ve gönderdiğin anda temizlenir.",
  revokeDevice: "Cihazı kaldır",
  revokeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  revokeConfirmDescription:
    "Hesabındaki oturumu kapatılır; yeni mesajları okuyamaz ve senin adına işlem yapamaz. Zaten sahip olduğu her şey onda kalır.",
  revoked: "Cihaz kaldırıldı",
  neverConnected: "Hiç bağlanmadı",
  neverConnectedNote: "Bu cihaz eşleşmeyi hiç tamamlamadı.",
  removeDevice: "Kaldır",
  removeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  removeConfirmDescription: "Eşleşmeyi hiç tamamlamadı. Hesabından kaldırılacak.",
  removeDone: "Cihaz kaldırıldı",
  revokeCommittedDegraded:
    "Cihaz kaldırıldı, ancak bazı görünümlerin güncellenmesi biraz sürebilir.",
  pairDevice: "Cihaz eşleştir",
  localDevice: "Bu cihaz",
  deviceName: (shortDeviceId: string) => `${shortDeviceId} cihazı`,
  enableAdmin: "Yöneticiliği etkinleştir",
  enableAdminSubtitle: "Bu hesabın kurtarma kelimelerini gir",
  seedWords: "Kurtarma kelimeleri",
  seedWordN: (index: number) => `${index}. kurtarma kelimesi`,
  showSeedWords: "Kelimeleri göster",
  pairNewDevice: "Cihaz eşleştir",
  pairNewDeviceSubtitle: "Yeni cihazda görünen eşleştirme kodunu gir",
  pairingCode: "Eşleştirme kodu",
  pair: "Eşleştir",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Oturum açık";
      case "revoked":
        return "Kaldırıldı";
      case "conflict":
        return "İlgi bekliyor";
      case "pending":
        return "Eşleştirme tamamlanmadı";
      case "inactive":
        return "Pasif";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "invalid_pairing_code":
        return "Eşleştirme kodu geçersiz.";
      case "pairing_code_too_long":
        return "Eşleştirme kodu çok uzun.";
      case "pairing_unavailable":
        return "Bağlantı eşleştirme için hazır değil.";
      case "pairing_approval_failed":
        return "Cihaz yetkilendirilemedi.";
      case "pairing_device_limit":
        return "Bu hesap en fazla cihaza ulaştı. Önce birini kaldır.";
      case "device_admin_required":
        return "Bunun için yönetici erişimi olan bir cihaz gerekiyor. Önce yöneticiliği etkinleştir.";
      case "device_admin_unavailable":
        return "Bu cihazın güvenli depolaması açılamadı. Bilgisayarında oturum açık olduğundan emin ol, sonra tekrar dene.";
      case "root_seed_mismatch":
        return "Bu kurtarma kelimeleri başka bir hesaba ait.";
      case "invalid_seed_phrase":
        return "Kurtarma kelimeleri geçersiz.";
      case "seed_input_too_long":
        return "Bu, kurtarma kelimeleri için fazla uzun.";
      case "device_generation_not_active":
        return "Bu cihaz artık etkin değil.";
      case "cannot_revoke_local_device":
        return "Kullandığın cihazı kaldıramazsın.";
      case "pairing_response_target_mismatch":
      case "device_admin_response_target_mismatch":
      case "device_response_target_mismatch":
        return "İşlem farklı bir cihaz için tamamlandı, bu yüzden buraya uygulanmadı.";
      default:
        return "Cihaz işlemi tamamlanamadı.";
    }
  },
};
