import { commandErrorMessage } from "../../commandErrors";
import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";



export const deviceMessages: MessageCatalog["devices"] = {
  thisDeviceRevokedShort: "Cihaz iptal edildi",
  thisDeviceRevoked: "Bu cihazın yetkisi iptal edildi",
  thisDeviceRevokedDetail: "Bu cihaz artık bağlanamaz ve arama yapamaz. Hesap verilerin burada duruyor; yeniden girmek için başka bir cihazını ya da kurtarma kelimelerini kullan.",
  title: "Cihazlar",
  adminState: "Hesap yönetimi",
  fieldTitle: "Cihaz haritası",
  fieldDescription: "Cihazların ve aralarındaki bağlantılar.",
  archiveTitle: "Kaldırılan cihazlar",
  connectedTitle: "Bağlı kişiler",
  connectedDescription: "Bu cihazın şu an bağlı olduğu kişiler.",
  connectedRefresh: "Bağlantıları yenile",
  connectedLoading: "Bağlantılar yükleniyor…",
  connectedUpdating: "Bağlantılar yenileniyor…",
  connectedUnavailable: "Bağlantı bilgisi henüz yok.",
  connectedUnavailableHint: "Ağ hazır olunca tekrar dene.",
  connectedReadFailed: "Bağlantılar yenilenemedi",
  connectedRetryHint: "Güncel bağlantıları görmek için tekrar dene.",
  connectedEmpty: "Bu cihaz şu an kimseye bağlı değil.",
  connectedPartial: "Bazı bağlantılar eksik olabilir.",
  connectedCaptured: "Son okuma",
  connectedCount: (count: number, partial: boolean) => `${partial ? "En az " : ""}${count} bağlı kişi`,
  connectedUnknownPeer: (prefix: string) => `Bağlantı ${prefix}`,
  connectedPath: (path: "direct" | "relayed" | "unknown") => path === "direct" ? "Doğrudan" : path === "relayed" ? "Sunucu üzerinden" : "Yol bilinmiyor",
  connectedHeldPath: (path: string) => `Bağlı · ${path}`,
  connectedConnections: (count: number) => `${count} bağlantı`,
  connectedRtt: (ms: number) => `En kısa gecikme: ${ms < 1 ? "<1" : ms} ms`,
  ledgerTitle: "Cihazların",
  ledgerDescription: "Önce bu cihaz, sonra diğer cihazların.",
  deviceCap: (active: number, limit: number) => `${limit} cihazdan ${active}`,
  securityNotesTitle: "Güvenlik notları",
  rootSeedNote:
    "Hesabını kurtarma kelimelerin yönetir. Eşleştirdiğin cihazlara gönderilmez.",
  pairingNote:
    "Eşleştirme hesabına bir cihaz ekler. Eşitlenmesi biraz sürebilir.",
  revocationNote:
    "Kaldırılan cihazın oturumu kapanır. Cihazda zaten olan bilgiler silinmez.",
  emptyTitle: "Bu cihaz listede yok",
  emptyDescription:
    "Bu cihaz hesabının cihaz listesinde görünmüyor. Birazdan tekrar dene.",
  unavailableTitle: "Cihazlar henüz kullanılamıyor",
  unavailableDescription:
    "Cihaz listesi henüz yüklenmedi. Tekrar dene.",
  onlyThisDeviceTitle: "Şimdilik yalnızca bu cihaz",
  onlyThisDeviceDescription:
    "Cihazların arasında eşitlemek için başka bir cihaz eşleştir.",
  activeCount: (count: number) => `${count} oturum açık`,
  pendingCount: (count: number) => `${count} eşleştirme tamamlanmadı`,
  inactiveCount: (count: number) => `${count} etkin değil`,
  conflictCount: (count: number) => `${count} sorunlu`,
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
  addedLabel: "Eklendi",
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
  endpointNotProjected: "Yok",
  copyDeviceId: "Cihaz kimliğini kopyala",
  copyEndpointId: "Uç nokta kimliğini kopyala",
  copyManifestId: "Cihaz listesi kimliğini kopyala",
  deviceIdCopied: "Cihaz kimliği kopyalandı.",
  deviceIdCopyFailed: "Cihaz kimliği kopyalanamadı.",
  endpointIdCopied: "Uç nokta kimliği kopyalandı.",
  endpointIdCopyFailed: "Uç nokta kimliği kopyalanamadı.",
  manifestCopied: "Cihaz listesi kimliği kopyalandı.",
  manifestCopyFailed: "Cihaz listesi kimliği kopyalanamadı.",
  technicalDetails: "Teknik ayrıntılar",
  manifestId: "Cihaz listesi kimliği",
  revokeExplanation:
    "Kaldırılan cihazın oturumu kapanır. Yeni mesajları okuyamaz, senin adına bir şey yapamaz.",
  revokeLocalNote: "Bu cihazı kullandığın için buradan kaldırılamaz.",
  revokedNote: "Bu cihazın oturumu kapatıldı.",
  revokeNeedsAdminNote:
    "Cihaz kaldırmak için önce bu cihazda hesap yönetimini aç.",
  revokeUnavailableNote: "Bu cihaz şu an kaldırılamaz.",
  removedTitle: "Cihaz bulunamadı",
  removedDescription: "Bu cihaz artık hesabının cihaz listesinde yok.",
  detailHelp:
    "Cihazlarından biri. Kaldırırsan oturumu kapanır.",
  pairingAuthorityExplanation:
    "Onaylarsan yeni cihaz hesabına eklenir. Kurtarma kelimelerin ona gönderilmez; eşitlenmesi biraz sürebilir.",
  pairingApproved: "Cihaz onaylandı",
  pairingApprovedDetail: (shortDeviceId: string) =>
    `${shortDeviceId} cihazı hesabına eklendi. Eşitlenmesi biraz sürebilir.`,
  adminSeedExplanation:
    "Kurtarma kelimelerinle bu cihaz hesabının cihazlarını yönetebilir. Kelimeler yalnızca bu formda durur, gönderince silinir.",
  revokeDevice: "Cihazı kaldır",
  revokeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  revokeConfirmDescription:
    "Oturumu kapanır; yeni mesajları okuyamaz, senin adına bir şey yapamaz. Üzerinde zaten olanlar kalır.",
  revoked: "Cihaz kaldırıldı",
  neverConnectedNote: "Bu cihaz eşleşmeyi hiç tamamlamadı.",
  removeDevice: "Kaldır",
  removeConfirmTitle: (name: string) => `${name} kaldırılsın mı?`,
  removeConfirmDescription: "Eşleşmeyi hiç tamamlamadı. Hesabından kaldırılır.",
  removeDone: "Cihaz kaldırıldı",
  revokeCommittedDegraded:
    "Cihaz kaldırıldı; bazı ekranların güncellenmesi biraz sürebilir.",
  pairDevice: "Cihaz eşleştir",
  localDevice: "Bu cihaz",
  deviceName: (shortDeviceId: string) => `${shortDeviceId} cihazı`,
  enableAdmin: "Hesap yönetimini aç",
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
        return "Sorunlu";
      case "pending":
        return "Eşleştirme tamamlanmadı";
      case "inactive":
        return "Etkin değil";
    }
  },
  // #32/#34: geri yükleme adımı (yedek araması, sonra kullanmadığın cihazlar) ve kullanılmayan cihaz şeridi.
  restore: {
    title: "Hesabın geri yükleniyor",
    searching: "Güvendiğin arkadaşlarında yedeğin aranıyor",
    searchingDetail:
      "Güvendiğin arkadaşların; arkadaşlarının, Space'lerinin ve ayarlarının şifreli bir kopyasını saklar. Birkaç dakika sürebilir; devam etsen de arama sürer.",
    found: "Yedek bulundu. Geri yükleniyor…",
    needsUnlock: "Yedeğin bulundu. Geri yüklemek için kilidi aç.",
    restore: "Geri yükle",
    installed: "Arkadaşların ve Space'lerin geri geldi",
    installedDetail: (contacts: number, spaces: number) => `${contacts} arkadaş ve ${spaces} Space geri yüklendi.`,
    continueWithoutBackup: "Yedek olmadan devam et",
    continue: "Devam et",
    reviewTitle: "Kullanmadığın cihazları kaldır",
    reviewLead: "Sen kaldırana kadar bu cihazlar yeni mesajlarını okuyabilir.",
    lastSeen: (ago: string) => `Son görülme ${ago}`,
    notSeen: "Geri yüklemeden beri görülmedi",
    removeSelected: (count: number) => `Seçilenleri kaldır (${count})`,
    keepAll: "Hepsini tut",
    removeTitle: (count: number) => `${count} cihaz kaldırılsın mı?`,
    removeDescription: "Artık mesajlarını almazlar. Elinde olan bir cihazı yeniden eşleştirebilirsin.",
    removed: (count: number) => `${count} cihaz kaldırıldı`,
    removeIncomplete: "Bazı cihazlar kaldırılamadı. Cihazlar'dan tekrar dene.",
    confirmTitle: "Yedeğin bulundu",
    confirmBody: (holder: string, date: string) => `Yedeğin ${holder} kişisinde bulundu (${date}). Geri yüklensin mi?`,
    notNow: "Şimdi değil",
    unused: (count: number) => `${count} cihaz bir süredir görülmedi. Sen kaldırana kadar yeni mesajları okuyabilir.`,
    unusedWhere: "Kurtarma kelimelerin olan bir cihazdan kaldır.",
    review: "İncele",
    stillUse: () => "Hâlâ kullanıyorum",
    platform: { windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>,
  },
  error: (code: string): string => commandErrorMessage("tr", code, "devices.error"),
};
