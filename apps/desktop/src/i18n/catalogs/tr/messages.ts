import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";



export const messagesMessages: MessageCatalog["messages"] = {
  mobileUnreadAtLeast: (count: number) => `En az ${count} okunmamış mesaj`,
  mobileNameUnavailable: "İsim bilinmiyor",
  mobilePin: "Sabitle",
  mobileUnpin: "Çıkar",
  // Navigation (design-system 10.9: "Direct messages" and "Canvases").
  navLabel: "Mesajlar",
  directMessages: "Özel mesajlar",
  searchPeople: "Kişi ara",
  noMatchingPeople: "Bu adla kimse yok.",
  noAcceptedPeopleNav: "Kabul ettiğin arkadaşlar burada görünür.",
  goToPeople: "Kişiler'e git",
  canvasesTitle: "Tuvaller",
  canvasCount: (count: number, limit: number) => `${count}/${limit}`,
  canvasLimitNote: (limit: number) =>
    `Bu cihazda en fazla ${limit} tuval olabilir.`,
  createCanvas: "Yeni tuval",
  createCanvasTitle: "Yeni tuval",
  createCanvasDetail:
    "Tuval birkaç sohbeti yan yana gösterir. Düzeni bu cihazda kalır.",
  create: "Oluştur",
  canvasName: "Tuval adı",
  canvasNamePlaceholder: "Hafta sonu planları",
  canvasNameInvalid: "Kontrol karakteri içermeyen kısa bir ad gir.",
  canvasCreateFailed: "Tuval bu cihazda oluşturulamadı.",
  renameCanvas: "Yeniden adlandır",
  renameCanvasTitle: "Tuvali yeniden adlandır",
  canvasRenameFailed: "Yeni ad bu cihaza kaydedilemedi.",
  canvasModalUnavailable:
    "Bu tuval artık yok. Pencereyi kapatıp tekrar dene.",
  canvasLimitReached: (limit: number) =>
    `Bu cihazda zaten ${limit} tuval var. Yenisi için birini sil.`,
  saveCanvasName: "Adı kaydet",
  canvasViewActions: (name: string) => `${name} işlemleri`,
  moveCanvasBackward: "Yukarı taşı",
  moveCanvasForward: "Aşağı taşı",
  deleteCanvasEllipsis: "Tuvali sil…",

  // Canvas stage and panels.
  canvasSubtitle: "Tuval · düzen bu cihazda",
  canvasBlankTitle: "Bu tuval boş",
  canvasBlankDetail: "Başlamak için bir sohbet ekle.",
  canvasBlankNoPeople:
    "Arkadaşlarınla sohbetleri buraya ekleyebilirsin.",
  canvasActions: "Panel araçları",
  canvasWorkspace: (name: string) => `${name} tuvali`,
  compactPanelSwitcher: "Gösterilen sohbet",
  conversationPanel: "Eklenecek kişi",
  choosePanelPerson: "Bir kişi ekle…",
  placePerson: "Kişiyi yerleştir",
  addPanel: "Sohbet ekle",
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
    "Bir sohbet okunamayacak kadar küçülürdü. Tuval değişmedi.",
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
  canvasCommitFailed: "Düzen kaydedilemedi, eski hâline döndü.",

  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Görünüm",
  appearanceClose: "Görünümü kapat",
  appearanceDefaultsTarget: "Mesajlar varsayılanları",
  appearanceClassicTarget: "Özel mesajlar görünümü",
  appearanceCanvasTarget: (name: string) => `${name} tuvali`,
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
  appearanceResetPanel: "Tuvalin stilini kullan",
  appearanceApplyCanvas: "Tüm tuvale uygula",
  appearanceOpenCanvas: "Tuval görünümü",
  appearanceOpenClassic: "Görünüm",
  appearanceOpenPanel: (name: string) => `${name} panelinin görünümü`,
  appearanceImportBackground: "Görsel seç",
  appearanceChooseBackground: "JPEG, PNG ya da WebP. Bu cihazda kalır.",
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
        return "JPEG, PNG ya da WebP bir görsel seç.";
      case "source-too-large":
        return "Bu görsel çok büyük.";
      case "decode-timeout":
        return "Görsel çok geç açıldı.";
      case "dimensions-too-large":
        return "Görselin eni ya da boyu çok büyük.";
      case "output-too-large":
        return "Görsel küçültülse de çok büyük.";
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
  deleteCanvasTitle: "Bu tuval silinsin mi?",
  deleteCanvasDetail: (name: string) =>
    `${name} ve bu cihazdaki düzeni kaldırılacak.`,
  deleteCanvasBoundary: "Sohbetlerin ve geçmişleri yerinde kalır.",
  confirmDeleteCanvas: "Tuvali sil",
  retryDeleteCanvas: "Tekrar dene",
  deleteCanvasFailed: (
    code: "ui_layout_write_failed" | "ui_layout_delete_unavailable",
  ) =>
    commandErrorMessage("tr", code, "messages.deleteCanvasFailed"),

  // The classic view.
  choosePerson: "Konuşacak birini seç",
  openConversationShort: "Sohbeti aç",
  noAcceptedPeopleTitle: "Henüz arkadaş yok",
  noAcceptedPeople:
    "Biriyle arkadaş olunca ona buradan yazabilirsin.",
  conversationWith: (name: string) => `${name} ile sohbet`,
  conversationActions: (name: string) => `${name} ile sohbet: diğer işlemler`,
  openProfile: (name: string) => `${name} profili`,
  conversationStart: "Bu cihazdaki sohbet burada başlıyor.",
  conversationStartEmpty:
    "Merhaba de.",

  // Timeline.
  timelineLabel: (name: string) => `${name} ile mesajlar`,
  loadingHistory: "Sohbet yükleniyor…",
  loadingOlder: "Eski mesajlar yükleniyor…",
  retryOlder: "Tekrar dene",
  olderFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.olderFailed"),
  historyFailedTitle: "Bu sohbet yüklenemedi",
  historyFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.historyRefreshFailed"),
  retryHistory: "Tekrar dene",
  historySyncing: (percent: string) => `Geçmiş diğer cihazlarından eşitleniyor… ${percent}`,
  today: "Bugün",
  yesterday: "Dün",
  newMessagesDivider: "Yeni mesajlar",
  needsNewerVersion: "Bu mesaj için Yappers'ın daha yeni bir sürümü gerekiyor",
  unreadableMessage: "Bu mesaj okunamıyor",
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
    "Silme herkesin cihazına ulaştıkça kaybolur. Değiştirilmiş bir uygulama kopyasını tutabilir.",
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
  draftTooLarge: "Mesaj 16.384 baytı aşıyor. Göndermek için kısalt.",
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
        return "Teslim edildi";
      case "notDelivered":
        return "Teslim edilmedi";
      case "unknown":
        return "Teslim bilinmiyor";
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
        return "Kaydedilmedi. Tekrar dene ya da sil.";
      case "queuedHere":
        return "Bu cihaza kaydedildi. Henüz karşı tarafın hiçbir cihazı onaylamadı.";
      case "inMailbox":
        return "Karşı tarafın bir cihazı alana kadar posta kutusunda bekliyor.";
      case "sent":
        return "Hesabından gönderildi. Bu cihazda teslim bilgisi yok.";
      case "delivered":
        return "Karşı tarafın bir cihazı teslimi onayladı.";
      case "notDelivered":
        return "Teslim durdu. Mesaj bu cihazda kalır.";
      case "unknown":
        return "Teslim durumu tam yenilenemedi.";
    }
  },
  deliveryRefreshFailed: (time: string) => `Mesaj ayrıntıları yüklenemedi · ${time} denendi`,
  deliveryRefreshRetrying: "Mesaj ayrıntıları yükleniyor…",
  retryDeliveryFacts: "Tekrar dene",
  retryDelivery: "Tekrar dene",
  retryRequested: "Tekrar deneniyor.",
  retryFailedTitle: "Tekrar denenemedi",
  cancelDelivery: "Teslimi iptal et",
  cancelDeliveryTitle: "Teslim iptal edilsin mi?",
  cancelDeliveryDetail: (name: string) =>
    `${name} kişisine göndermeyi bırakır ve posta kutusundaki kopyayı geri çeker. Mesaj bu cihazda kalır.`,
  keepDelivery: "Denemeye devam et",
  cancelRequested: "Teslim iptal edildi.",
  cancelMailboxKeptTitle: "Teslim durdu, posta kutusundaki kopya kaldı",
  cancelMailboxKeptDetail:
    "Gönderme durdu ama posta kutusundaki kopya geri çekilemedi. Karşı taraf yine de alabilir.",
  cancelNothingTitle: "İptal edilecek bir şey yok",
  cancelNothingDetail: "Mesaj zaten teslim edilmişti.",
  cancelNoLongerNeeded: "Mesaj zaten teslim edildi; iptal edilecek bir şey yok.",
  cancelFailedTitle: "İptal edilemedi",
  diagnosticCode: (code: string) => `Hata kodu: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profil",
  profileAdvanced: "Gelişmiş",
  profileUnavailable: "Profil kullanılamıyor",
  profileUnavailableDetail:
    "Bu kişiyle artık arkadaş değilsin; profili gösterilmiyor.",
  profileAbout: "Hakkında",
  profileAccountId: "Hesap kimliği",
  profileRelationship: "İlişki",
  localControls: "Bu cihazda",
  localControlsDetail:
    "Geçmiş ve okundu bilgisi her cihazında ayrı tutulur.",
  clearThisDeviceEllipsis: "Bu cihazdan temizle…",
  clearThisDeviceTitle: "Bu cihazdaki kopya temizlensin mi?",
  clearThisDeviceDetail: (name: string) =>
    `${name} ile sohbetin ve okundu bilgisi bu cihazdan silinir. Geri alınamaz.`,
  clearThisDeviceBoundary:
    "Onun kopyası ve diğer cihazlarındaki sohbet kalır.",
  clearConfirmWord: "temizle",
  clearConfirmPrompt: (word: string) => `Onaylamak için "${word}" yaz`,
  confirmClearThisDevice: "Bu cihazdan temizle",
  blockEllipsis: "Engelle…",
  blockPerson: "Engelle",
  blockTitle: (name: string) => `${name} engellensin mi?`,
  blockDetail:
    "Artık sana mesaj gönderemez ve profilindeki değişiklikleri göremez. Engeli sonra Kişiler'den kaldırabilirsin.",
  // #37: mesaj bilgisi (ne zaman gönderildi, bu cihaz ne zaman aldı) ve bu cihazın saati.
  messageInfo: "Mesaj bilgisi",
  messageSentAt: "Gönderildi",
  messageReceivedAt: "Alındı",
  messageInfoClockNote: "Gönderilme saati gönderenin, alınma saati bu cihazın saatine göre.",
  clockOff: (amount: string, behind: boolean) => (behind ? `Bu cihazın saati ~${amount} geride` : `Bu cihazın saati ~${amount} ileride`),
  clockOffDetail: "Mesajlar sunucunun saatini kullanır; sıraları doğru kalır.",
  clockOffUncorrected: (amount: string) => `Mesajlar bu cihazın ~${amount} kaymış saatini taşır. Saati düzelt.`,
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
