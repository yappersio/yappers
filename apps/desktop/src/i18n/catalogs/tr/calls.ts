import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

export const callsMessages: MessageCatalog["calls"] = {
  authorizationEnded: {
    blocked_locally: "Bu kişiyi engellediğin için arama bitti.",
    contact_ended: "Arkadaşlık bittiği için arama bitti.",
    authority_changed: "Arama izinleri değiştiği için arama bitti.",
  },
  peerNeedsUpdate: (name: string) => `${name} için Yappers güncellenmeli.`,
  startCall: (name: string) => `${name} kişisini sesli ara`,
  startVideoCall: (name: string) => `${name} ile görüntülü ara`,
  incomingVideoCall: "Görüntülü arama",
  noticeMissedVideo: (name: string) => `Cevapsız görüntülü arama: ${name}`,
  missedVideoCall: "Cevapsız görüntülü arama",
  notificationVideoTitle: (name: string) => `${name} görüntülü arıyor`,
  callingThem: (name: string) => `${name} aranıyor…`,
  theyAreCalling: (name: string) => `${name} seni arıyor`,
  inCallWith: (name: string) => `${name} ile aramadasın`,
  callOffline: "Arama için bağlantı gerekir",

  incomingLabel: "Gelen arama",
  incomingCaption: "Gelen sesli arama",
  allowMicrophone: "Mikrofona izin ver",
  allowCamera: "Kameraya izin ver",
  microphoneDenied: "Arama için mikrofon izni gerekir",
  microphoneDeniedInCall: "Mikrofon izni kapalı",
  cameraDeniedVoiceOnly: "Kamera izni yok. Arama sesli devam eder.",
  accept: "Kabul et",
  decline: "Reddet",
  acceptCall: (name: string) => `${name} kişisinin aramasını kabul et`,
  declineCall: (name: string) => `${name} kişisinin aramasını reddet`,
  acceptLeaves: (channel: string) => `Kabul edersen ${channel} kanalından çıkarsın`,
  acceptLeavesUnknown: "Kabul edersen ses kanalından çıkarsın",
  acceptLeavesStopsStream: (channel: string) =>
    `Kabul edersen ${channel} kanalından çıkarsın ve yayının durur`,
  acceptLeavesUnknownStopsStream: "Kabul edersen ses kanalından çıkarsın ve yayının durur",

  stageLabel: (name: string) => `${name} ile sesli arama`,
  enlargeCall: "Aramayı büyüt",
  shrinkCall: "Aramayı küçült",
  backToChat: "Sohbete dön",
  calling: "Aranıyor…",
  ringing: "Çalıyor…",
  connecting: "Bağlanıyor…",
  inCall: "Aramada",
  cancelCall: "İptal et",
  cancelCallLabel: (name: string) => `${name} kişisine aramayı iptal et`,
  hangUp: "Kapat",
  hangUpLabel: (name: string) => `${name} ile aramayı kapat`,

  panelLabel: "Sesli arama",
  panelPlace: "Özel mesaj",
  panelEnd: "Bitir",
  showCall: "Aramayı göster",
  panelCalling: (name: string) => `${name} aranıyor…`,
  panelRinging: (name: string) => `${name} kişisinde çalıyor…`,
  panelConnecting: (name: string) => `${name} ile bağlanılıyor…`,
  panelInCall: (name: string) => `${name} ile aramadasın`,
  openConversation: (name: string) => `${name} ile sohbeti aç`,

  callLine: (outcome, direction, length): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Arama, ${length}`;
      case "missed":
        return "Cevapsız arama";
      case "no_answer":
        return "Cevap verilmedi";
      case "declined":
        return incoming ? "Reddettin" : "Reddedildi";
      case "declined_try_later":
        return "Reddedildi. Daha sonra tekrar dene.";
      case "busy":
        return incoming ? "Cevapsız arama (meşguldün)" : "Meşgul";
      case "unavailable":
        return "Ulaşılamadı";
      case "cancelled":
        return "İptal edildi";
      case "answered_elsewhere":
        return "Başka bir cihazda halledildi";
      case "failed":
        return "Arama başarısız";
    }
  },

  noticeBusyIncoming: (name: string) => `Sen aramadayken ${name} aradı`,
  noticeNoAnswer: (name: string) => `${name} cevap vermedi`,
  noticeDeclined: (name: string) => `${name} aramayı reddetti`,
  noticeDeclinedTryLater: (name: string) => `${name} reddetti. Daha sonra tekrar dene.`,
  noticeBusy: (name: string) => `${name} başka bir aramada`,
  noticeUnavailable: (name: string) => `${name} şu an ulaşılamıyor`,
  noticeMissed: (name: string) => `Cevapsız arama: ${name}`,
  noticeFailed: (name: string) => `${name} ile arama beklenmedik şekilde bitti`,
  noticeHandledElsewhere: "Arama başka bir cihazda halledildi",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `${channel} kanalındaki sesli arama bitti: artık ${space} içinde değilsin.`,
  noticeVoiceLostChannel: (channel: string) =>
    `${channel} kanalındaki sesli arama bitti: kanal artık yok.`,
  noticeVoiceLost: (channel: string) => `${channel} kanalındaki sesli arama bitti.`,
  noticeVoiceLostUnknown: "Sesli arama bitti.",
  noticeVoiceConnectionLost: "Arama bitti: bağlantı koptu",
  noticeAudioDeviceLost:
    "Mikrofonun ya da hoparlörün durdu. Geri gelince yeniden bağlanır.",
  noticeAudioDeviceFallback:
    "Ses cihazın gitti. Geri gelene kadar sistemin varsayılan cihazı kullanılıyor.",
  noticeAudioDeviceBack: "Ses cihazın geri geldi.",
  noticeNoMicrophone: "Mikrofon bulunamadı. Bir mikrofon takana kadar sesin kapalı kalır.",

  // The call's own notice while its audio devices do not run (`CallAudioNotice`).
  audioNoticeLabel: "Arama sesi",
  audioDownBusy: "Mikrofonun ve hoparlörün açılamadı. Başka bir uygulama kullanıyor olabilir.",
  audioDownNotFound: "Mikrofon ya da hoparlör bulunamadı. Birini tak ya da başkasını seç.",
  audioDownPermission: "Yappers'ın mikrofonu kullanma izni yok. Sistemin gizlilik ayarlarından izin ver.",
  audioDownFormat: "Ses cihazın Yappers'ın kullanabileceği bir biçimde açılmıyor. Başkasını seç.",
  audioDownUnknown: "Mikrofonun ve hoparlörün açılamadı.",
  audioDownUnsupported: "Bu cihazda ses henüz desteklenmiyor.",
  audioNoMicrophone: "Diğerlerini duyuyorsun ama onlar seni duymuyor. Mikrofon bulunamadı.",
  audioRetrying: "Tekrar deneniyor…",
  audioTryAgain: "Tekrar dene",
  audioSettings: "Ses ayarları",

  askLeaveAndCall: (channel: string, name: string) =>
    `${channel} kanalından çıkıp ${name} kişisi aransın mı?`,
  askHangUpAndCall: (current: string, name: string) =>
    `${current} ile aramayı kapatıp ${name} kişisi aransın mı?`,
  askCancelAndCall: (current: string, name: string) =>
    `${current} aramasını iptal edip ${name} kişisi aransın mı?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `${caller} kişisinin aramasını reddedip ${name} kişisi aransın mı?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `${channel} kanalından çıkılıp ${caller} kişisinin araması reddedilsin ve ${name} aransın mı?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `${name} araması iptal edilip ${channel} kanalına geçilsin mi?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `${name} ile arama kapatılıp ${channel} kanalına geçilsin mi?`,
  askStopStreamAndMove: (channel: string) =>
    `Kanal değiştirirsen yayının durur. ${channel} kanalına geçilsin mi?`,
  askDescriptionStopStream: "Bu ses kanalından çıkarsan ekran paylaşımın biter.",
  askAlsoStopsStream: "Ekran paylaşımın da durur.",
  askDescriptionLeave: (channel: string) =>
    `Aynı anda tek arama. Önce ${channel} kanalından çıkarsın.`,
  askDescriptionHangUp: (current: string) =>
    `Aynı anda tek arama. Önce ${current} ile arama biter.`,
  askDescriptionCancel: (current: string) =>
    `Aynı anda tek arama. Önce ${current} araması iptal edilir.`,
  askDescriptionDecline: (caller: string) =>
    `Aynı anda tek arama. Önce ${caller} kişisinin araması reddedilir.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Aynı anda tek arama. Önce ${channel} kanalından çıkarsın, ${caller} kişisinin aramasını reddedersin.`,
  confirmLeaveAndCall: "Çık ve ara",
  confirmHangUpAndCall: "Kapat ve ara",
  confirmCancelAndCall: "İptal et ve ara",
  confirmDeclineAndCall: "Reddet ve ara",
  confirmLeaveDeclineAndCall: "Çık, reddet ve ara",
  confirmCancelAndJoin: "İptal et ve katıl",
  confirmHangUpAndJoin: "Kapat ve katıl",
  confirmStopStreamAndMove: "Durdur ve geç",
  unknownChannel: "bu ses kanalı",
  askChanged: "Bu arada araman değişti. Tekrar dene.",
  endFailed: "Arama bitmedi. Tekrar dene.",
  ringGone: "Sen yanıtlamadan arama bitti.",

  endsCall: (channel: string | null) =>
    channel === null
      ? "Araman biter."
      : `${channel} kanalındaki araman biter.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Araman biter ve yayının durur."
      : `${channel} kanalındaki araman biter ve yayının durur.`,
  endsCallWith: (name: string) => `${name} ile araman da biter.`,
  declinesCallFrom: (name: string) => `${name} kişisinin araması da reddedilir.`,
  stopsWatching: (name: string) =>
    `${name} kişisinin yayınını izlemen de durur.`,

  notificationTitle: (name: string) => `${name} arıyor`,
  notificationTitleHidden: "Gelen arama",
  notificationBody: "Yanıtlamak ya da reddetmek için Yappers'ı aç.",

  errorMessage: (code: string): string => commandErrorMessage("tr", code, "calls.errorMessage"),
};
