import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";



export const messagesMessages: MessageCatalog["messages"] = {
  mobileUnreadAtLeast: (count: number) => `En az ${count} okunmamış mesaj`,
  mobileNameUnavailable: "İsim bilinmiyor",
  mobilePin: "Sabitle",
  mobileUnpin: "Çıkar",
  // Navigation (design-system 10.9: "Direct messages" and "Canvases").
  navLabel: "Mesajlar",
  directMessages: "Doğrudan mesajlar",
  searchPeople: "Kişi ara",
  noMatchingPeople: "Bu adla kimse yok.",
  noAcceptedPeopleNav: "Kabul ettiğin arkadaşlar burada görünür.",
  goToPeople: "Kişiler'e git",
  canvasesTitle: "Tuvaller",
  canvasCount: (count: number, limit: number) => `${count}/${limit}`,
  canvasLimitNote: (limit: number) =>
    `Bu cihazda en fazla ${limit} Tuval tutabilirsin.`,
  createCanvas: "Yeni Tuval",
  createCanvasTitle: "Yeni Tuval",
  createCanvasDetail:
    "Tuval birkaç konuşmayı yan yana gösterir. Düzeni bu cihazda kalır.",
  create: "Oluştur",
  canvasName: "Tuval adı",
  canvasNamePlaceholder: "Hafta sonu planları",
  canvasNameInvalid: "Kontrol karakteri içermeyen kısa bir ad gir.",
  canvasCreateFailed: "Tuval bu cihazda oluşturulamadı.",
  renameCanvas: "Yeniden adlandır",
  renameCanvasTitle: "Tuvali yeniden adlandır",
  canvasRenameFailed: "Yeni ad bu cihaza kaydedilemedi.",
  canvasModalUnavailable:
    "Bu Tuval artık kullanılamıyor. Pencereyi kapatıp yeniden dene.",
  canvasLimitReached: (limit: number) =>
    `Bu cihazda zaten ${limit} Tuval var. Yenisi için birini sil.`,
  saveCanvasName: "Adı kaydet",
  canvasViewActions: (name: string) => `${name} işlemleri`,
  moveCanvasBackward: "Yukarı taşı",
  moveCanvasForward: "Aşağı taşı",
  deleteCanvasEllipsis: "Tuvali sil…",

  // Canvas stage and panels.
  canvasSubtitle: "Tuval · düzen bu cihazda",
  canvasBlankTitle: "Bu Tuval boş",
  canvasBlankDetail: "Yerleştirmeye başlamak için bir konuşma ekle.",
  canvasBlankNoPeople:
    "Kabul ettiğin arkadaşlarla konuşmalar buraya eklenebilir.",
  canvasActions: "Panel araçları",
  canvasWorkspace: (name: string) => `${name} Tuvali`,
  compactPanelSwitcher: "Gösterilen konuşma",
  conversationPanel: "Eklenecek kişi",
  choosePanelPerson: "Bir kişi ekle…",
  placePerson: "Kişiyi yerleştir",
  addPanel: "Konuşma ekle",
  replaceFocusedPanel: "Paneli değiştir",
  splitPanelLeft: "Sola ekle",
  splitPanelRight: "Sağa ekle",
  splitPanelAbove: "Üste ekle",
  splitPanelBelow: "Alta ekle",
  splitPanelWith: (edge: "left" | "right" | "above" | "below", name: string) => {
    switch (edge) {
      case "left":
        return `${name} kişisini sola ekle`;
      case "right":
        return `${name} kişisini sağa ekle`;
      case "above":
        return `${name} kişisini üste ekle`;
      case "below":
        return `${name} kişisini alta ekle`;
    }
  },
  focusPanel: (name: string) => `${name} paneline odaklan`,
  panelActions: (name: string) => `${name} paneli işlemleri`,
  movePanelLeft: "Sola taşı",
  movePanelRight: "Sağa taşı",
  movePanelAbove: "Yukarı taşı",
  movePanelBelow: "Aşağı taşı",
  swapWithFocused: "Yer değiştir",
  equalizePanels: "Panelleri eşitle",
  closePanel: "Paneli kapat",
  canvasConstraintRejected:
    "Bir konuşma okunamayacak kadar küçülürdü. Tuval değiştirilmedi.",
  dragStarted: (name: string) => `${name} paneli taşınıyor.`,
  dragInvalid: "Buraya bırakılamaz.",
  dragTargetSwap: (name: string) => `${name} paneliyle yer değiştirmek için bırak.`,
  dragTargetReplace: (name: string) => `${name} panelinin yerine koymak için bırak.`,
  dragTargetExisting: (name: string) =>
    `${name} için zaten bir panel var. Ona odaklanmak için bırak.`,
  dragTargetEdge: (edge: "left" | "right" | "above" | "below", name: string) => {
    switch (edge) {
      case "left":
        return `${name} panelinin soluna yerleştirmek için bırak.`;
      case "right":
        return `${name} panelinin sağına yerleştirmek için bırak.`;
      case "above":
        return `${name} panelinin üstüne yerleştirmek için bırak.`;
      case "below":
        return `${name} panelinin altına yerleştirmek için bırak.`;
    }
  },
  dragTargetOuterEdge: (edge: "left" | "right" | "above" | "below") => {
    switch (edge) {
      case "left":
        return "Sol kenara yerleştirmek için bırak.";
      case "right":
        return "Sağ kenara yerleştirmek için bırak.";
      case "above":
        return "Üst kenara yerleştirmek için bırak.";
      case "below":
        return "Alt kenara yerleştirmek için bırak.";
    }
  },
  dragCommitted: "Panel taşındı.",
  dragCancelled: "Taşıma iptal edildi. Düzen eskisi gibi.",
  resizeBetween: (before: string, after: string) =>
    `${before} ile ${after} arasını yeniden boyutlandır`,
  resizePanelValue: (value: string) => `Ayırıcı ${value} konumunda`,
  resizeStarted: "Paneller yeniden boyutlandırılıyor.",
  resizeCancelled: "Boyutlandırma iptal edildi. Boyutlar eskisi gibi.",
  resizeCommitted: "Panel boyutları kaydedildi.",
  canvasCommitFailed: "Düzen kaydedilemedi. Eski haline döndü.",

  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Görünüm",
  appearanceClose: "Görünümü kapat",
  appearanceDefaultsTarget: "Mesajlar varsayılanları",
  appearanceClassicTarget: "Doğrudan mesajlar görünümü",
  appearanceCanvasTarget: (name: string) => `${name} Tuvali`,
  appearancePanelTarget: "Bu panel",
  appearanceGroupSurface: "Yüzey",
  appearanceGroupMessages: "Mesajlar",
  appearanceGroupBackground: "Arka plan",
  appearanceBackground: "Arka plan",
  appearanceBackgroundNone: "Yok",
  appearanceBackgroundCanvas: "Pencere",
  appearanceBackgroundMuted: "Sade",
  appearanceBackgroundAccent: "Vurgu",
  appearanceManagedImage: "Senin görselin",
  appearanceFrameStrength: "Çerçeve belirginliği",
  appearanceFrameTint: "Çerçeve tonu",
  appearanceFrameNeutral: "Nötr",
  appearanceFrameAccent: "Vurgu",
  appearancePanelRadius: "Panel köşesi",
  appearanceIncomingBubble: "Onun mesajları",
  appearanceOutgoingBubble: "Senin mesajların",
  appearanceBubbleRadius: "Balon köşesi",
  appearanceNeutral: "Düz",
  appearanceSoft: "Yumuşak balon",
  appearanceAccent: "Vurgulu balon",
  appearanceUndo: "Geri al",
  appearanceResetPanel: "Tuval stilini kullan",
  appearanceApplyCanvas: "Tüm Tuvale uygula",
  appearanceOpenCanvas: "Tuval görünümü",
  appearanceOpenClassic: "Görünüm",
  appearanceOpenPanel: (name: string) => `${name} panelinin görünümü`,
  appearanceImportBackground: "Görsel seç",
  appearanceChooseBackground: "JPEG, PNG veya WebP. Bu cihazda kalır.",
  appearanceImportingBackground: "Görsel hazırlanıyor…",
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
        return "JPEG, PNG veya WebP bir görsel seç.";
      case "source-too-large":
        return "Bu görsel çok büyük.";
      case "decode-timeout":
        return "Bu görselin açılması çok uzun sürdü.";
      case "dimensions-too-large":
        return "Bu görselin eni ya da boyu çok fazla piksel.";
      case "output-too-large":
        return "Bu görsel iyileştirmeden sonra da çok büyük.";
      case "storage-failed":
        return "Görsel bu cihaza kaydedilemedi.";
      case "decode-failed":
        return "Bu görsel açılamadı.";
    }
  },
  appearanceImageFit: "Görsel sığdırma",
  appearanceImageCover: "Doldur",
  appearanceImageContain: "Sığdır",
  appearanceImagePositionX: "Yatay konum",
  appearanceImagePositionY: "Dikey konum",
  appearanceImageDim: "Karartma",
  appearanceImageBlur: "Bulanıklık",
  appearanceImageTint: "Ton",
  appearanceImageTintNone: "Yok",
  appearanceImageTintDark: "Koyu",
  appearanceImageTintLight: "Açık",
  appearanceBackgroundUnavailable: "Bu arka plan görseli eksik ya da okunamıyor.",
  appearanceRemoveBackground: "Arka planı kaldır",
  pixels: (value: string) => `${value} px`,

  // Dialogs.
  deleteCanvasTitle: "Bu Tuval silinsin mi?",
  deleteCanvasDetail: (name: string) =>
    `${name} ve bu cihazdaki düzeni kaldırılacak.`,
  deleteCanvasBoundary: "Konuşmaların ve geçmişleri yerinde kalır.",
  confirmDeleteCanvas: "Tuvali sil",
  retryDeleteCanvas: "Tekrar dene",
  deleteCanvasFailed: (
    code: "ui_layout_write_failed" | "ui_layout_delete_unavailable",
  ) =>
    commandErrorMessage("tr", code, "messages.deleteCanvasFailed"),

  // The classic view.
  choosePerson: "Konuşacak birini seç",
  openConversationShort: "Konuşmayı aç",
  noAcceptedPeopleTitle: "Henüz arkadaş yok",
  noAcceptedPeople:
    "Biriyle birbirinizi arkadaş olarak kabul ettiğinizde ona buradan yazabilirsin.",
  conversationWith: (name: string) => `${name} ile konuşma`,
  conversationActions: (name: string) => `${name} ile konuşma: diğer işlemler`,
  openProfile: (name: string) => `${name} profili`,
  conversationStart: "Bu cihazdaki konuşmanız burada başlıyor.",
  conversationStartEmpty:
    "Merhaba de.",

  // Timeline.
  timelineLabel: (name: string) => `${name} ile mesajlar`,
  loadingHistory: "Konuşma yükleniyor…",
  loadingOlder: "Eski mesajlar yükleniyor…",
  retryOlder: "Yeniden dene",
  olderFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.olderFailed"),
  historyFailedTitle: "Bu konuşma yüklenemedi",
  historyFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.historyRefreshFailed"),
  retryHistory: "Yeniden dene",
  historySyncing: (percent: string) => `Geçmiş diğer cihazlarından eşitleniyor… ${percent}`,
  today: "Bugün",
  yesterday: "Dün",
  newMessagesDivider: "Yeni mesajlar",
  needsNewerVersion: "Bu mesaj için Yappers'ın daha yeni bir sürümü gerekiyor",
  jumpToNew: (count: number) =>
    count === 0 ? "En yeniye git" : `${count} yeni mesaj`,
  newMessagesFrom: (name: string, count: number) => `${name} kişisinden ${count} yeni mesaj`,
  authorYou: "Sen",
  messageActions: "Mesaj işlemleri",
  copyText: "Metni kopyala",
  copied: "Kopyalandı",
  copyFailed: "Panoya kopyalanamadı.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Mesajı düzenle",
  deleteMessage: "Mesajı sil",
  editedMarker: "(düzenlendi)",
  saveEdit: "Kaydet",
  cancelEdit: "Vazgeç",
  editFailed: "Düzenleme kaydedilemedi",
  deleteMessageTitle: "Bu mesaj silinsin mi?",
  deleteMessageDetail:
    "Herkesin cihazına silme ulaştıkça kaldırılır. Değiştirilmiş bir uygulama kopyasını saklayabilir.",
  changeError: (code: string) => commandErrorMessage("tr", code, "messages.changeError"),

  reactionFailed: "Tepki değiştirilemedi",
  reactionQueued: "Tepki sıraya alındı",
  reactionError: (code: string) => commandErrorMessage("tr", code, "messages.reactionError"),

  // Composer.
  composerPlaceholder: (name: string) => `${name} kişisine mesaj`,
  mobileComposerPlaceholder: "Mesaj yaz…",
  composerLabel: (name: string) => `${name} kişisine mesaj`,
  enterToSend: "Göndermek için Enter",
  e2eeStatement: "Uçtan uca şifreli",
  e2eeAbbreviation: "E2EE",
  composerE2eeTooltip: "Mesajlar uçtan uca şifreli ve önce senin cihazlarında saklanır",
  composerE2eeBandDetail: "önce senin cihazlarında saklanır",
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Bu mesaj 16.384 baytı aşıyor. Göndermek için kısalt.",
  send: "Gönder",
  sending: "Gönderiliyor…",
  sent: "Gönderildi",
  retrySend: "Tekrar gönder",
  discardMessage: "Vazgeç",
  sendFailed: (code: string) => commandErrorMessage("tr", code, "messages.sendFailed"),

  // Delivery (design-system 6.48: never "read"; DM-7: one label per real state).
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "queuedHere"
      | "inMailbox"
      | "sent"
      | "delivered"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Gönderilmeyi bekliyor";
      case "sending":
        return "Gönderiliyor";
      case "notSent":
        return "Gönderilmedi";
      case "queuedHere":
        return "Bu cihazda sırada";
      case "inMailbox":
        return "Posta kutusunda";
      case "sent":
        return "Gönderildi";
      case "delivered":
        return "İletildi";
      case "notDelivered":
        return "İletilmedi";
      case "unknown":
        return "İletim bilinmiyor";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "queuedHere"
      | "inMailbox"
      | "sent"
      | "delivered"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Önceki mesajlardan sonra gönderilir.";
      case "sending":
        return "Bu cihaza kaydediliyor.";
      case "notSent":
        return "Kaydedilmedi. Yeniden dene ya da sil.";
      case "queuedHere":
        return "Bu cihaza kaydedildi. Cihazlarından henüz hiçbiri onaylamadı.";
      case "inMailbox":
        return "Cihazlarından biri alana kadar posta kutularında bekliyor.";
      case "sent":
        return "Hesabından gönderildi. Bu cihazda alındı bilgisi tutulmuyor.";
      case "delivered":
        return "Cihazlarından biri ulaştığını onayladı.";
      case "notDelivered":
        return "İletim durdu. Mesaj bu cihazda kalır.";
      case "unknown":
        return "İletim durumu tam yenilenemedi.";
    }
  },
  deliveryRefreshFailed: (time: string) => `Mesaj ayrıntıları yüklenemedi · ${time} denendi`,
  deliveryRefreshRetrying: "Mesaj ayrıntıları yükleniyor…",
  retryDeliveryFacts: "Yeniden dene",
  retryDelivery: "Tekrar dene",
  retryRequested: "Yeniden deneme istendi.",
  retryFailedTitle: "Yeniden deneme başlamadı",
  cancelDelivery: "İletimi iptal et",
  cancelDeliveryTitle: "Bu iletim iptal edilsin mi?",
  cancelDeliveryDetail: (name: string) =>
    `${name} kişisine ulaşmayı denemeyi bırakır ve posta kutusundaki kopyayı geri çeker. Mesaj bu cihazdaki geçmişinde kalır.`,
  keepDelivery: "Denemeye devam et",
  cancelRequested: "İletim iptal edildi.",
  cancelMailboxKeptTitle: "İletim durdu, posta kutusundaki kopya kaldı",
  cancelMailboxKeptDetail:
    "Denemeyi bıraktı ama posta kutusundaki kopya geri çekilemedi. Yine de alabilir.",
  cancelNothingTitle: "İptal edilecek bir şey yok",
  cancelNothingDetail: "Bu iletim zaten tamamlanmıştı.",
  cancelNoLongerNeeded: "Bu iletim zaten tamamlandı, iptal edilecek bir şey yok.",
  cancelFailedTitle: "İptal edilemedi",
  diagnosticCode: (code: string) => `Tanı kodu: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profil",
  profileAdvanced: "Gelişmiş",
  profileUnavailable: "Profil kullanılamıyor",
  profileUnavailableDetail:
    "Bu kişiyle artık arkadaş değilsiniz, bu yüzden profili gösterilmiyor.",
  profileAbout: "Hakkında",
  profileAccountId: "Hesap kimliği",
  profileRelationship: "İlişki",
  localControls: "Bu cihazda",
  localControlsDetail:
    "Geçmiş ve okundu durumu her cihazında ayrı tutulur.",
  clearThisDeviceEllipsis: "Bu cihazdan temizle…",
  clearThisDeviceTitle: "Bu cihazdaki kopya temizlensin mi?",
  clearThisDeviceDetail: (name: string) =>
    `${name} ile konuşman ve okundu durumu bu cihazdan kaldırılır. Bu geri alınamaz.`,
  clearThisDeviceBoundary:
    "Onun kopyası ve diğer cihazların konuşmayı korur.",
  clearConfirmWord: "temizle",
  clearConfirmPrompt: (word: string) => `Onaylamak için "${word}" yaz`,
  confirmClearThisDevice: "Bu cihazdan temizle",
  blockEllipsis: "Engelle…",
  blockPerson: "Engelle",
  blockTitle: (name: string) => `${name} engellensin mi?`,
  blockDetail:
    "Artık sana mesaj gönderemez ve profil değişikliklerini göremez. Engeli daha sonra Kişiler'den kaldırabilirsin.",
  // #37: mesaj bilgisi (ne zaman gönderildi, bu cihaz ne zaman aldı) ve bu cihazın saati.
  messageInfo: "Mesaj bilgisi",
  messageSentAt: "Gönderildi",
  messageReceivedAt: "Alındı",
  messageInfoClockNote: "Gönderilme saati yazarın, alınma saati bu cihazın saatidir.",
  clockOff: (amount: string, behind: boolean) => (behind ? `Bu cihazın saati ~${amount} geride` : `Bu cihazın saati ~${amount} ileride`),
  clockOffDetail: "Bu arada mesajlar sunucunun saatini kullanır, sıraları doğru kalır.",
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} sn` : unit === "minute" ? `${value} dk` : `${value} sa`,
  clockHowToFix: "Nasıl düzeltilir",
  clockFixTitle: "Cihazın saatini düzelt",
  clockFixLead: "Otomatik tarih ve saati aç:",
  clockFixSteps: {
    windows: "Ayarlar > Saat ve dil > Tarih ve saat: Saati otomatik olarak ayarla'yı aç, sonra Şimdi eşitle'ye bas.",
    macos: "Sistem Ayarları > Genel > Tarih ve Saat: Saati ve tarihi otomatik olarak ayarla'yı aç.",
    linux: "Terminalde timedatectl set-ntp true komutunu çalıştır.",
    android: "Ayarlar > Sistem > Tarih ve saat: Saati otomatik ayarla'yı aç.",
    ios: "Ayarlar > Genel > Tarih ve Saat: Otomatik Olarak Ayarla'yı aç.",
  },
  controlFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.controlFailed"),
};
