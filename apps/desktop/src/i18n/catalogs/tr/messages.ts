import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";



export const messagesMessages: MessageCatalog["messages"] = {
  mobileNameUnavailable: "İsim bilinmiyor",
  // Direct-message navigation.
  navLabel: "Mesajlar",
  directMessages: "Özel mesajlar",
  searchPeople: "Kişi ara",
  goToPeople: "Kişiler'e git",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Görünüm",
  appearanceClose: "Görünümü kapat",
  appearanceDefaultsTarget: "Mesajlar varsayılanları",
  appearanceChatTarget: "Bu sohbet",
  appearanceGroupMessages: "Mesajlar",
  appearanceGroupBackground: "Arka plan",
  appearanceBackgroundFill: "Dolgu",
  appearanceBackgroundNone: "Yok",
  appearanceBackgroundAccent: "Vurgu",
  appearanceManagedImage: "Senin görselin",
  appearanceIncomingBubble: "Onun mesajları",
  appearanceOutgoingBubble: "Senin mesajların",
  appearanceBubbleRadius: "Balon köşesi",
  appearanceNeutral: "Düz",
  appearanceSoft: "Yumuşak balon",
  appearanceAccent: "Vurgulu balon",
  appearanceUndo: "Geri al",
  appearanceOpen: "Sohbet görünümü",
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

  // The classic view.
  choosePerson: "Konuşacak birini seç",
  openConversationShort: "Sohbeti aç",
  noAcceptedPeopleTitle: "Henüz arkadaş yok",
  noAcceptedPeople:
    "Biriyle arkadaş olunca ona buradan yazabilirsin.",
  conversationWith: (name: string) => `${name} ile sohbet`,
  conversationActions: (name: string) => `${name} ile sohbet: diğer işlemler`,
  openProfile: (name: string) => `${name} kişisinin profili`,
  conversationStartDivider: "Bu cihazdaki sohbetin başlangıcı",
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
  needsNewerVersion: "Bu mesajı görmek için Yappers'ı güncelle",
  unreadableMessage: "Bu mesaj okunamıyor",
  jumpToNew: (count: number) =>
    count === 0 ? "En yeniye git" : `${count} yeni mesaj`,
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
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
    "Herkes için silinir. Değiştirilmiş bir uygulama kopyasını tutabilir.",
  changeError: (code: string) => commandErrorMessage("tr", code, "messages.changeError"),

  reactionFailed: "Tepki değiştirilemedi",
  pinMessage: "Mesajı sabitle",
  unpinMessage: "Sabitlemeyi kaldır",
  pinnedMarker: "Sabitlendi",
  pinnedOpen: "Sabitlenen mesajlar",
  pinnedClose: "Sabitlenen mesajları kapat",
  pinnedEmpty: "Bu sohbette henüz sabitlenen mesaj yok.",
  pinnedLoading: "Sabitlenen mesajlar yükleniyor…",
  pinnedErrorTitle: "Sabitlenenler yüklenemedi",
  pinnedMore: "Daha fazla göster",
  pinTimeline: (name: string) => `${name} bir mesajı sabitledi`,
  pinFailed: "Mesaj sabitlenemedi",
  unpinFailed: "Sabitleme kaldırılamadı",
  reactionError: (code: string) => commandErrorMessage("tr", code, "messages.reactionError"),

  // Composer.
  pokes: {
    action: "Dürt",
    menu: (name: string) => `${name} için dürtme işlemleri`,
    mute: "Bu kişiden dürtme alma",
    unmute: "Bu kişiden dürtme al",
    received: (name: string) => `👋 ${name} seni dürttü`,
    peerOff: (name: string) => `${name} dürtme kabul etmiyor`,
    unreachable: "Dürtme gönderilemedi. Karşı tarafın cihazına ulaşılamadı.",
    offline: "Çevrimiçi değil",
    muted: (name: string) => `${name} kişisinden dürtme almıyorsun`,
    wait: (seconds: number) => `${seconds} sn bekle`,
    unavailable: "Dürtme burada kullanılamıyor",
    selfOff: "Aynı seçeneği açan arkadaşları dürtmek için “Dürtme al”ı aç.",
  },

  composerPlaceholder: (name: string) => `${name} kişisine mesaj`,
  mobileComposerPlaceholder: "Mesaj…",
  composerLabel: (name: string) => `${name} kişisine mesaj`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "Mesaj çok uzun. Göndermek için kısalt.",
  send: "Gönder",
  sending: "Gönderiliyor…",
  sent: "Gönderildi",
  retrySend: "Tekrar gönder",
  resendNeedsFiles: "Tekrar gönder (dosyaları yeniden göndermek için tekrar seç)",
  discardMessage: "Vazgeç",
  sendFailed: (code: string) => commandErrorMessage("tr", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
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
      case "sent":
        return "Gönderildi";
      case "delivered":
        return "Teslim edildi";
      case "read":
        return "Okundu";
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
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Önceki mesajlardan sonra gönderilir.";
      case "sending":
        return "Mesajın gönderiliyor.";
      case "notSent":
        return "Kaydedilmedi. Tekrar dene ya da sil.";
      case "sent":
        return "Hesabından gönderildi. Bu cihazda teslim bilgisi yok.";
      case "delivered":
        return "Karşı tarafın bir cihazı teslimi onayladı.";
      case "read":
        return "Bu mesaj okundu.";
      case "notDelivered":
        return "Teslim durdu. Mesaj bu cihazda kalır.";
      case "unknown":
        return "Teslim durumu tam yenilenemedi.";
    }
  },
  deliveryRefreshFailed: (time: string) => `Mesaj ayrıntıları yüklenemedi · son deneme ${time}`,
  deliveryRefreshRetrying: "Mesaj ayrıntıları yükleniyor…",
  retryDeliveryFacts: "Tekrar dene",
  retryDelivery: "Tekrar dene",
  retryRequested: "Tekrar deneniyor.",
  retryFailedTitle: "Tekrar denenemedi",
  cancelDelivery: "Teslimi iptal et",
  cancelDeliveryTitle: "Teslim iptal edilsin mi?",
  cancelDeliveryDetail: (name: string) =>
    `${name} kişisine göndermeyi bırakır. Mesaj bu cihazda kalır.`,
  keepDelivery: "Denemeye devam et",
  cancelRequested: "Gönderim iptal edildi.",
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
  profileGroupTrust: "Güven",
  profileGroupHistory: "Geçmiş",
  profileGroupFriendship: "Arkadaşlık",
  localControls: "Bu cihazda",
  localControlsDetail:
    "Her cihazın kendi geçmişini tutar.",
  clearThisDeviceEllipsis: "Bu cihazdan temizle…",
  clearThisDeviceTitle: "Bu cihazdan temizlensin mi?",
  clearThisDeviceDetail: (name: string) =>
    `${name} ile sohbetin bu cihazdan silinir. Geri alınamaz.`,
  clearThisDeviceBoundary:
    "Onun kopyası ve diğer cihazlarındaki sohbet kalır.",
  clearConfirmWord: "temizle",
  clearConfirmPrompt: (word: string) => `Onaylamak için "${word}" yaz`,
  confirmClearThisDevice: "Cihazdan temizle",
  blockEllipsis: "Engelle…",
  blockPerson: "Engelle",
  blockTitle: (name: string) => `${name} engellensin mi?`,
  blockDetail:
    "Sana yazamaz, profil değişikliklerini göremez. Kişiler'den engeli kaldırabilirsin.",
  // #37: mesaj bilgisi (ne zaman gönderildi, bu cihaz ne zaman aldı) ve bu cihazın saati.
  messageInfo: "Mesaj bilgisi",
  messageSentAt: "Gönderildi",
  messageReceivedAt: "Alındı",
  messageSource: "Kaynak",
  messageInfoClockNote: "Gönderilme saati gönderene, alınma saati bu cihaza göre.",
  clockOff: (amount: string, behind: boolean) => (behind ? `Bu cihazın saati ~${amount} geride` : `Bu cihazın saati ~${amount} ileride`),
  clockOffDetail: "Mesajlar sunucunun saatini kullanır; sıraları doğru kalır.",
  clockOffUncorrected: (amount: string) => `Mesajlar bu cihazın ~${amount} kaymış saatini taşır. Saati düzelt.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} sn` : unit === "minute" ? `${value} dk` : `${value} sa`,
  clockHowToFix: "Nasıl düzeltilir",
  clockOpenSettings: "Tarih ve saat ayarlarını aç",
  clockFixTitle: "Cihazın saatini düzelt",
  clockFixLead: "Otomatik tarih ve saati aç:",
  clockFixSteps: {
    windows: "Ayarlar > Saat ve dil > Tarih ve saat: Saati otomatik olarak ayarla'yı aç, sonra Şimdi eşitle'ye bas.",
    macos: "Sistem Ayarları > Genel > Tarih ve Saat: Saati ve tarihi otomatik olarak ayarla'yı aç.",
    linux: "Terminalde timedatectl set-ntp true komutunu çalıştır.",
    android: "Ayarlar > Sistem > Tarih ve saat: Saati otomatik ayarla'yı aç.",
    ios: "Ayarlar > Genel > Tarih ve Saat: Otomatik Olarak Ayarla'yı aç.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Geçmişi iste",
    tipLabel: "Geçmiş isteme hakkında",
    tip: (name: string) =>
      `Bu cihazda sohbetler eksik mi? Kopyasını ${name} göndersin. Bir kez onaylar, seçtiğin mesajlar burada görünür. Fotoğraf ve dosyalar açınca yüklenir.`,
    rangeLegend: "Ne kadar geriye",
    range7: "Son 7 gün",
    range30: "Son 30 gün",
    range90: "Son 90 gün",
    rangeAll: "Hepsi",
    rangeDays: (days: number) => `Son ${days} gün`,
    chooseLine: (name: string) => `${name} kendi tarafında bir kez onaylar.`,
    ask: (name: string) => `${name} kişisinden iste`,
    waiting: (name: string) => `${name} bekleniyor`,
    getting: (done: number, total: number | null) =>
      total === null ? `Şimdiye kadar ${done} mesaj` : `Yaklaşık ${total} mesajdan ${done} tanesi`,
    done: "Geçmiş eklendi",
    doneButton: "Tamam",
    ended: "Bazı mesajlar gelmedi",
    noAnswer: "Henüz yanıt yok",
    askAgain: "Yeniden iste",
    stop: "Durdur",
    stateAsked: "İstendi",
    stateGetting: "Mesajlar alınıyor",
    stateAdded: "Eklendi",
    restoreHint: "Eski mesajlar bu cihazda yok",
    restoreAction: "Geçmişi iste",
    dismiss: "Kapat",
    messageInfo: (name: string) => `Kaynak: ${name} kopyası`,
    restoredMarker: (name: string) => `(${name} kopyasından geri geldi)`,
    restoredTip: (name: string) => `Bu mesaj geri yüklemeden sonra ${name} kopyasından geri geldi. Sonradan yaptığın düzenlemeler eksik olabilir.`,
    bellRow: (name: string, range: string) => `${name} sohbet geçmişini istiyor · ${range}`,
    deviceLine: (time: string) => `${time} önce eklenen bir cihazdan istendi`,
    cardSend: "Gönder",
    cardDecline: "Reddet",
    confirmTitle: "Sohbet geçmişin gönderilsin mi?",
    confirmText: (name: string, range: string) =>
      `Bu sohbetin kopyası (${range}) şu kişiye gider: ${name}. Yalnızca gerçekten o olduğundan eminsen onayla.`,
    confirmSend: "Gönder",
    sending: "Geçmiş gönderiliyor",
    sent: "Geçmiş gönderildi",
    securityBell: (name: string, device: string) =>
      `${name} ile sohbet geçmişi şu cihazdan istendi: ${device}`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("tr", code, "messages.controlFailed"),
};
