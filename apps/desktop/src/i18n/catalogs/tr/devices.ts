import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const deviceMessages: MessageCatalog["devices"] = {
  title: "Cihazlar",
  adminState: "Yönetici kontrolleri",
  fieldTitle: "Cihaz alanı",
  fieldDescription: "Aynı asıl cihaz kayıt defterinin uzamsal bir görünümü.",
  moreDevices: (count: number) => `+${count} daha`,
  moreDeviceCount: (count: number) => `+${count}`,
  moreLabel: "daha",
  showAllDevices: (count: number) => `${count} cihazın tümünü göster`,
  hideAllDevices: "Tam cihaz listesini gizle",
  archiveTitle: "İptal edilmiş nesiller",
  ledgerTitle: "Cihaz kayıt defteri",
  ledgerDescription:
    "Cihaz nesilleri, yerel kimliğe ve tam arka uç durumuna göre sıralanır.",
  securityNotesTitle: "Yetki notları",
  securityNotesDescription:
    "Kök tohum, hesap yetkisini yönetir. Cihaz durumu geçerli manifesti yansıtır; ulaşılabilirliği, senkronizasyonu, işletim sistemini veya konumu bildirmez.",
  rootSeedNote:
    "Kök tohum hesap yetkisini denetler ve eşleştirme sırasında asla aktarılmaz.",
  pairingNote:
    "Eşleştirme tam olarak bir cihaz neslini yetkilendirir; hazır olma durumu yine de arka ucun yetişmesini gerektirir.",
  revocationNote:
    "İptal işlemi, kabul edilen nesil ucunu dondurur. O cihazda zaten bulunan bilgiyi silemez.",
  emptyTitle: "Cihaz projeksiyonu kullanılamıyor",
  emptyDescription:
    "Hub, geçerli hesap anlık görüntüsünde yerel cihazı yansıtmadı.",
  activeCount: (count: number) => `${count} etkin`,
  inactiveCount: (count: number) => `${count} pasif`,
  conflictCount: (count: number) => `${count} ilgi bekliyor`,
  revokedCount: (count: number) => `${count} iptal edildi`,
  openDetails: (name: string, generation: number) =>
    `${name}, ${generation}. nesil ayrıntılarını aç`,
  endpointAvailable: "Uç nokta kimliği mevcut",
  endpointUnavailable: "Yansıtılan uç nokta kimliği yok",
  inspectorEyebrow: "Cihaz ayrıntısı",
  closeDetails: "Cihaz ayrıntılarını kapat",
  localMarker: "Yerel cihaz nesli",
  remoteMarker: "Hesap cihazı nesli",
  deviceId: "Cihaz kimliği",
  generationLabel: "Nesil",
  endpoint: "Iroh uç nokta kimliği",
  endpointNotProjected: "Yansıtılmadı",
  copyDeviceId: "Cihaz kimliğini kopyala",
  copyEndpointId: "Uç nokta kimliğini kopyala",
  copyManifestId: "Manifest kimliğini kopyala",
  manifestCopied: "Manifest kimliği kopyalandı.",
  manifestCopyFailed: "Manifest kimliği kopyalanamadı.",
  technicalDetails: "Teknik ayrıntılar",
  manifestId: "Geçerli manifest kimliği",
  governanceTitle: "Yönetişim",
  localRevokeUnavailable:
    "Bu yerel cihaz, cihaz işlemi üzerinden kendini iptal edemez.",
  remoteGovernanceDescription:
    "Yetki değişiklikleri tam olarak bu cihaz kimliğini ve neslini hedefler.",
  removedTitle: "Cihaz artık yansıtılmıyor",
  removedDescription:
    "Seçilen cihaz nesli, en güncel asıl anlık görüntüde bulunmuyor.",
  detailHelp:
    "Cihaz ayrıntıları en güncel hesap anlık görüntüsünden gelir ve tam olarak bir cihaz neslini tanımlar.",
  pairingAuthorityExplanation:
    "Bu yükü onaylamak yeni bir cihaz neslini yetkilendirir. Kök tohum aktarılmaz ve yeni cihazın hazır olabilmesi için önce yetişmeyi tamamlaması gerekir.",
  pairingApproved: "Cihaz yetkilendirmesi başlatıldı",
  pairingApprovedDetail: (shortDeviceId: string, generation: number) =>
    `${shortDeviceId} cihazı, ${generation}. nesil, yetkilendirildi. Hazır olma durumu yine de arka uç yetişmesine ve kuruluma bağlıdır.`,
  adminSeedExplanation:
    "Bu tohum, bu cihazda kök yönetici yetkisinin kilidini açar. Yalnızca bu formda girildiği haliyle tutulur ve gönderilmeden önce temizlenir.",
  revokeTitle: "Cihaz neslini iptal et",
  exactDeviceGeneration: (shortDeviceId: string, generation: number) =>
    `${shortDeviceId} cihazı, ${generation}. nesil`,
  strictFreezeExplanation:
    "Sıkı dondurma iptali, bu cihaz nesli için kabul edilen son zincir ucunu tam olarak dondurur.",
  strictFreezeFutureOperations:
    "Bu nesilden gelecek işlemler artık kabul edilmeyecek.",
  strictFreezeRecipientSlots:
    "Gelecekteki paket alıcı yuvaları bu nesli dışlayacak.",
  strictFreezeKnownPlaintext:
    "Bu cihazın zaten sahip olduğu bilgi tekrar bilinmez hale getirilemez.",
  strictFreezeUnseenOperations:
    "Bu nesilden gelen görülmemiş çevrimdışı işlemler reddedilebilir.",
  confirmRevoke: "Bu nesli iptal et",
  revokeCommittedTitle: "Cihaz yetkisi iptal edildi",
  revokeCommitted: "Kökle imzalanan yönetişim değişikliği uygulandı.",
  revokeCommittedDegradedTitle: "Yetki iptal edildi; yenileme ilgi bekliyor",
  revokeCommittedDegraded:
    "Yönetişim değişikliği uygulandı, ancak bazı yerel görünüm veya ağ yenileme işlemleri tamamlanmadı.",
  frozenSequence: "Dondurulmuş sıra",
  activeDevices: (count: number) => `${count} etkin cihaz`,
  pairDevice: "Cihaz eşleştir",
  manageWithSeed: "Tohumla yönet",
  localDevice: "Bu cihaz",
  deviceName: (shortDeviceId: string) => `${shortDeviceId} cihazı`,
  revokeAccess: "Erişimi iptal et",
  enableAdmin: "Yöneticiliği etkinleştir",
  enableAdminSubtitle: "Bu hesabın kurtarma kelimelerini gir",
  seedWords: "Kurtarma kelimeleri",
  pairNewDevice: "Yeni cihaz eşleştir",
  pairNewDeviceSubtitle: "Yeni cihazda görünen eşleştirme kodunu gir",
  pairingCode: "Eşleştirme kodu",
  pair: "Eşleştir",
  adminEnabled: "Bu cihazda yöneticilik etkinleştirildi.",
  pairingStarted: (shortDeviceId: string, generation: number) =>
    `${shortDeviceId} cihazı, ${generation}. nesil, yetkilendirildi. Senkronizasyon başladı.`,
  pairingStartedRefreshPending: (shortDeviceId: string, generation: number) =>
    `${shortDeviceId} cihazı, ${generation}. nesil, yetkilendirildi. Cihaz listesi yenilemesi beklemede.`,
  revokeConfirmation: (name: string) =>
    `${name} kalıcı olarak iptal edilecek. Bu cihazdan gelen senkronize edilmemiş değişiklikler reddedilecek ve kurtarılamayacak. Cihazlarının senkronize olduğundan emin ol. Devam edilsin mi?`,
  revoked: "Cihaz iptal edildi.",
  revokedLocalRefreshFailed:
    "Cihaz iptal edildi. Yerel görünüm yenilenemedi; uygulamayı yeniden başlat.",
  revokedNetworkRefreshFailed:
    "Cihaz iptal edildi. Ağ yeniden bağlandığında değişiklik yayılacak.",
  status: (status: DeviceSnapshot["status"]): string => {
    switch (status) {
      case "active":
        return "Etkin";
      case "revoked":
        return "İptal edildi";
      case "conflict":
        return "İlgi bekliyor";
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
      case "device_admin_required":
        return "Tohumu tutan bir cihaz gerekiyor.";
      case "device_admin_unavailable":
        return "Yerel tohum kasası açılamadı. Veri dizinini ve işletim sistemi oturumunu kontrol et.";
      case "root_seed_mismatch":
        return "Bu tohum başka bir hesaba ait.";
      case "invalid_seed_phrase":
        return "Kurtarma kelimeleri geçersiz.";
      case "seed_input_too_long":
        return "Tohum girişi çok uzun.";
      case "device_generation_not_active":
        return "Bu cihaz nesli artık etkin değil.";
      case "cannot_revoke_local_device":
        return "Şu anda burada kullandığın cihazı iptal edemezsin.";
      case "pairing_response_target_mismatch":
      case "device_admin_response_target_mismatch":
      case "device_response_target_mismatch":
        return "İşlem farklı bir hedef için tamamlandı ve bu görünüme uygulanmadı.";
      default:
        return "Cihaz işlemi tamamlanamadı.";
    }
  },
};
