import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const messagesMessages: MessageCatalog["messages"] = {
  routeTitle: "Mesajlar",
  classicTitle: "Klasik",
  views: "Mesaj görünümleri",
  canvasTitle: "Tuval",
  createCanvas: "Tuval oluştur",
  createCanvasTitle: "Tuval oluştur",
  create: "Oluştur",
  canvasName: "Tuval adı",
  canvasNamePlaceholder: "Bu Tuvale bir ad ver",
  canvasNameInvalid: "Kontrol karakteri içermeyen kısa bir Tuval adı gir.",
  canvasCreateFailed: "Tuval bu cihazda oluşturulamadı.",
  renameCanvas: "Tuvali yeniden adlandır",
  renameCanvasTitle: "Tuvali yeniden adlandır",
  canvasRenameFailed: "Tuval adı bu cihaza kaydedilemedi.",
  canvasModalUnavailable:
    "Tuval yerleşimi artık kullanılamıyor. Bu iletişim kutusunu kapat ve tekrar dene.",
  saveCanvasName: "Adı kaydet",
  canvasViewActions: (name: string) => `${name} için eylemler`,
  moveCanvasBackward: "Tuvali geri taşı",
  moveCanvasForward: "Tuvali ileri taşı",
  deleteCanvas: "Tuvali sil",
  moreCanvases: "Diğer Tuvaller",
  searchCanvases: "Tuvallerde ara",
  noMatchingCanvases: "Eşleşen Tuval yok.",
  canvasBlankTitle: "Bu Tuval boş",
  canvasBlankDetail: "Bu yerel görünümü oluşturmak için bir konuşma paneli ekle.",
  canvasBlankBoundary:
    "Tuval yerleşimi bu cihazda saklanan bir sunumdur. Mesaj geçmişini değiştirmez.",
  canvasActions: "Tuval paneli eylemleri",
  manageCanvasPanels: "Tuval panellerini yönet",
  canvasWorkspace: (name: string) => `${name} Tuval çalışma alanı`,
  compactPanelSwitcher: "Tuval paneli",
  conversationPanel: "Konuşma",
  addPanel: "Panel ekle",
  allConversationsOpen: "Kabul edilmiş her konuşma burada zaten açık.",
  replaceFocusedPanel: "Odaktaki paneli değiştir",
  splitPanelLeft: "Sola böl",
  splitPanelRight: "Sağa böl",
  splitPanelAbove: "Üste böl",
  splitPanelBelow: "Alta böl",
  splitPanelWith: (edge: "left" | "right" | "above" | "below", name: string) => {
    switch (edge) {
      case "left":
        return `${name} ile sola böl`;
      case "right":
        return `${name} ile sağa böl`;
      case "above":
        return `${name} ile üste böl`;
      case "below":
        return `${name} ile alta böl`;
    }
  },
  focusPanel: (name: string) => `${name} paneline odaklan`,
  panelActions: (name: string) => `${name} paneli için eylemler`,
  movePanelLeft: "Paneli sola taşı",
  movePanelRight: "Paneli sağa taşı",
  movePanelAbove: "Paneli üste taşı",
  movePanelBelow: "Paneli alta taşı",
  swapWithFocused: "Odaktaki panelle değiştir",
  equalizePanels: "Panelleri eşitle",
  closePanel: "Paneli kapat",
  canvasConstraintRejected:
    "O yerleşim bir konuşmayı okunamaz hale getirir. Tuval değiştirilmedi.",
  dragPanel: (name: string) => `${name} panelini sürükle`,
  dragStarted: (name: string) => `${name} paneli sürükleniyor.`,
  dragInvalid: "Geçerli bir Tuval bırakma hedefi yok.",
  dragTargetCenter: (_panelId: string) => "Hedef panelle değiştir.",
  dragTargetEdge: (
    edge: "left" | "right" | "above" | "below",
    _panelId: string,
  ) => {
    switch (edge) {
      case "left":
        return "Paneli hedef panelin soluna taşı.";
      case "right":
        return "Paneli hedef panelin sağına taşı.";
      case "above":
        return "Paneli hedef panelin üstüne taşı.";
      case "below":
        return "Paneli hedef panelin altına taşı.";
    }
  },
  dragTargetOuterEdge: (edge: "left" | "right" | "above" | "below") => {
    switch (edge) {
      case "left":
        return "Paneli Tuvalin sol kenarına taşı.";
      case "right":
        return "Paneli Tuvalin sağ kenarına taşı.";
      case "above":
        return "Paneli Tuvalin üst kenarına taşı.";
      case "below":
        return "Paneli Tuvalin alt kenarına taşı.";
    }
  },
  dragCommitted: "Panel taşıma işlemi uygulandı.",
  dragCancelled: "Panel taşıma iptal edildi. Uygulanan yerleşim geri yüklendi.",
  resizePanels: "Bitişik Tuval panellerini yeniden boyutlandır",
  resizePanelValue: (value: string) => `Ayırıcı: ${value}`,
  resizeStarted: "Bitişik Tuval panelleri yeniden boyutlandırılıyor.",
  resizeCancelled:
    "Tuval yeniden boyutlandırma iptal edildi. Uygulanan oranlar geri yüklendi.",
  resizeCommitted: "Tuval paneli oranları güncellendi.",
  canvasCommitFailed:
    "Tuval yerleşimi kaydedilemedi. Uygulanan yerleşim geri yüklendi.",
  appearanceEyebrow: "Yerel sunum",
  appearanceTitle: "Mesajlar görünümü",
  appearanceClose: "Mesajlar görünümünü kapat",
  appearanceDefaultsTarget: "Mesajlar varsayılanları",
  appearanceClassicTarget: "Klasik görünüm",
  appearanceCanvasTarget: (name: string) => `${name} Tuvali`,
  appearancePanelTarget: "Konuşma paneli",
  appearanceMaterial: "Materyal",
  appearanceSolid: "Opak",
  appearanceSoftGlass: "Yumuşak cam",
  appearanceBackground: "Arka plan",
  appearanceBackgroundNone: "Yok",
  appearanceBackgroundCanvas: "Tuval",
  appearanceBackgroundMuted: "Soluk",
  appearanceBackgroundAccent: "Vurgu",
  appearanceManagedImage: "Yönetilen görsel",
  appearanceSurfaceOpacity: "Yüzey opaklığı",
  appearanceFrameStrength: "Çerçeve yoğunluğu",
  appearanceFrameTint: "Çerçeve tonu",
  appearancePanelRadius: "Panel yarıçapı",
  appearanceIncomingBubble: "Gelen balonu",
  appearanceOutgoingBubble: "Giden balonu",
  appearanceBubbleRadius: "Balon yarıçapı",
  appearanceNeutral: "Nötr",
  appearanceSoft: "Yumuşak",
  appearanceAccent: "Vurgu",
  appearanceUndo: "Geri al",
  appearanceResetPanel: "Tuval stiline sıfırla",
  appearanceApplyCanvas: "Tuvale uygula",
  appearanceOpenCanvas: "Tuval görünümünü özelleştir",
  appearanceOpenClassic: "Klasik görünümü özelleştir",
  appearanceOpenPanel: (name: string) => `${name} panelini özelleştir`,
  appearanceImportBackground: "Yerel arka plan görseli içe aktar",
  appearanceChooseBackground: "JPEG, PNG veya WebP seç",
  appearanceImportingBackground: "Yerel görsel işleniyor",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Bir JPEG, PNG veya WebP görseli seç.";
      case "source-too-large":
        return "Seçilen görsel çok büyük.";
      case "decode-timeout":
        return "Seçilen görselin çözülmesi çok uzun sürdü.";
      case "dimensions-too-large":
        return "Seçilen görselin boyutları çok büyük.";
      case "output-too-large":
        return "Optimize edilen görsel hâlâ çok büyük.";
      case "storage-failed":
        return "İşlenen görsel bu cihazda depolanamadı.";
      case "decode-failed":
        return "Seçilen görsel çözülemedi.";
    }
  },
  appearanceImageFit: "Görsel sığdırma",
  appearanceImageCover: "Kapla",
  appearanceImageContain: "Sığdır",
  appearanceImagePositionX: "Yatay konum",
  appearanceImagePositionY: "Dikey konum",
  appearanceImageDim: "Okunabilirlik karartması",
  appearanceImageBlur: "Arka plan bulanıklığı",
  appearanceImageTint: "Okunabilirlik tonu",
  appearanceImageTintNone: "Yok",
  appearanceImageTintDark: "Koyu",
  appearanceImageTintLight: "Açık",
  appearanceBackgroundLoading: "Yönetilen arka plan yükleniyor",
  appearanceBackgroundUnavailable:
    "Bu yönetilen arka plan eksik veya okunamadı.",
  appearanceRemoveBackground: "Kullanılamayan arka planı kaldır",
  deleteCanvasTitle: "Bu Tuval silinsin mi?",
  deleteCanvasDetail:
    "Bu, Tuval yerleşimini ve yerel sunum ayarlarını kaldırır.",
  deleteCanvasBoundary: "Mesajlar ve konuşma geçmişi silinmez.",
  confirmDeleteCanvas: "Tuvali sil",
  retryDeleteCanvas: "Tuvali silmeyi tekrar dene",
  deleteCanvasFailed: (
    code: "ui_layout_write_failed" | "ui_layout_delete_unavailable",
  ) =>
    code === "ui_layout_write_failed"
      ? "Tuval yerel yerleşim deposundan silinemedi. Tekrar dene."
      : "Tuval silme artık kullanılamıyor. Bu iletişim kutusunu kapat ve tekrar dene.",
  choosePerson: "Kabul edilmiş bir kişi seç",
  choosePersonDetail:
    "Özel konuşmalar yalnızca kabul edilmiş ilişkiler için kullanılabilir.",
  noAcceptedPeople: "Kullanılabilir kabul edilmiş kişi yok.",
  openConversation: (name: string) => `${name} ile konuşmayı aç`,
  conversationWith: (name: string) => `${name} ile konuşma`,
  openProfile: (name: string) => `${name} adlı kişinin profilini aç`,
  timeline: "Bu cihazdaki konuşma geçmişi",
  loadingHistory: "Konuşma geçmişi yükleniyor",
  loadingOlder: "Daha eski mesajlar yükleniyor",
  loadOlder: "Daha eski mesajları yükle",
  retryOlder: "Eski mesajları tekrar dene",
  olderFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Daha eski mesajlar yüklenemedi. Tekrar dene.",
  emptyHistory: "Bu cihazın geçmişinde mesaj yok.",
  historyFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Konuşma geçmişi bu cihazda yüklenemedi.",
  historyRefreshFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "Yeni geçmiş yenilenemedi. Mevcut mesajlar kullanılabilir durumda kalır.",
  retryHistory: "Geçmişi tekrar dene",
  sentAt: (time: string) => `Gönderim zamanı: ${time}`,
  jumpToNew: (count: number) => `${count} yeni mesaj · Atla`,
  readOnThisDevice: (archiveSeq: string) =>
    `Bu cihazda ${archiveSeq} arşiv sırasına kadar okundu.`,
  messageDraft: "Mesaj taslağı",
  composerPlaceholder: "Bir mesaj yaz",
  byteCount: (count: number, limit: number) => `${count} / ${limit} bayt`,
  draftTooLarge: "Mesaj en fazla 16384 UTF-8 baytı olabilir.",
  send: "Gönder",
  sending: "Gönderiliyor",
  sendFailed: (code: string) => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "packet_payload_too_large":
        return "Mesaj çok büyük.";
      case "packet_network_unavailable":
        return "Mesaj bu cihazda kuyruğa alınamadı.";
      case "packet_delivery_failed":
        return "Mesaj gönderilemedi. Taslağın hâlâ burada.";
      default:
        return `Mesaj gönderilemedi. Taslağın hâlâ burada. Tanı kodu: ${code}`;
    }
  },
  deliveryState: (
    state: "pending" | "queued" | "verified" | "failed" | "degraded",
  ) => {
    switch (state) {
      case "pending":
        return "Doğrulanmış bir alındı bekleniyor";
      case "queued":
        return "Posta kutusuna gönderildi · Kuyrukta";
      case "verified":
        return "Alındı doğrulandı";
      case "failed":
        return "İletim ilgi bekliyor";
      case "degraded":
        return "İletim durumu tam olarak yenilenemedi";
    }
  },
  deliveryRefreshFailed:
    "İletim etkinliği yenilenemedi. Kanıtlanmamış mesajlar nötr kalır.",
  deliveryRefreshing: "İletim bilgileri yenileniyor",
  retryDelivery: "İletimi tekrar dene",
  retryPending: "Tekrar deneme isteniyor",
  retryFailed: (code: string) => `Tekrar deneme başarısız oldu. Tanı kodu: ${code}`,
  profileEyebrow: "Konuşma profili",
  profileUnavailable: "Profil kullanılamıyor",
  profileDisplayName: "Görünen ad",
  profileAbout: "Hakkında",
  profileStatusNotPresence: "Durum (çevrimiçi bilgisi değil)",
  profileAccountId: "Hesap kimliği",
  profileRelationship: "İlişki",
  profileNotProvided: "Belirtilmemiş",
  localControls: "Yerel kontroller",
  localControlsDetail:
    "Konuşma geçmişi ve okunma durumu her cihazda ayrı ayrı saklanır.",
  clearThisDevice: "Bu cihazdaki geçmişi temizle",
  clearThisDeviceTitle: "Bu cihazdaki geçmiş temizlensin mi?",
  clearThisDeviceDetail:
    "Bu, konuşma geçmişini ve okunma durumunu yalnızca bu cihazdan kaldırır.",
  clearThisDeviceBoundary:
    "Karşı tarafın kopyasını veya başka bir cihazda saklanan geçmişi kaldırmaz.",
  confirmClearThisDevice: "Bu cihazı temizle",
  blockPerson: "Kişiyi engelle",
  controlFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    `Konuşma işlemi başarısız oldu. Tanı kodu: ${code}`,

  // The DM timeline's Space-invitation card (MVP plan section 2.4): a
  // message whose trimmed text is exactly one recognized Space link renders
  // as this compact card instead of the raw link text. The Join button
  // itself reuses `scopedSpaces.join`.
  spaceInviteCardTitle: "Space daveti",
  spaceInviteCardKind: (kind: "invite" | "join") =>
    kind === "invite"
      ? "Kişiye özel davet bağlantısı"
      : "Space katılım bağlantısı",
};
