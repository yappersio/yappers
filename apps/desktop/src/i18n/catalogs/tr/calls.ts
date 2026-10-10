import type { MessageCatalog } from "../../types";

export const callsMessages: MessageCatalog["calls"] = {
  authorizationEnded: {
    blocked_locally: "Bu hesabı engellediğiniz için görüşme sona erdi.",
    contact_ended: "Arkadaşlık artık etkin olmadığı için görüşme sona erdi.",
    authority_changed: "Görüşmenin yetkileri değiştiği için görüşme sona erdi.",
  },
  peerNeedsUpdate: (name: string) => `${name} bunun için Yappers'ı güncellemeli.`,
  startCall: (name: string) => `${name} ile sesli görüşme başlat`,
  callingThem: (name: string) => `${name} aranıyor…`,
  theyAreCalling: (name: string) => `${name} seni arıyor`,
  inCallWith: (name: string) => `${name} ile görüşmedesin`,
  callOffline: "Görüşmeler için bağlantı gerekir",

  incomingLabel: "Gelen arama",
  incomingCaption: "Gelen sesli arama",
  accept: "Kabul et",
  accepting: "Kabul ediliyor…",
  decline: "Reddet",
  acceptCall: (name: string) => `${name} kişisinden gelen aramayı kabul et`,
  declineCall: (name: string) => `${name} kişisinden gelen aramayı reddet`,
  acceptLeaves: (channel: string) => `Kabul edersen ${channel} kanalından ayrılırsın`,
  acceptLeavesUnknown: "Kabul edersen ses kanalından ayrılırsın",
  acceptLeavesStopsStream: (channel: string) =>
    `Kabul edersen ${channel} kanalından ayrılırsın ve yayının durur`,
  acceptLeavesUnknownStopsStream: "Kabul edersen ses kanalından ayrılırsın ve yayının durur",

  stageLabel: (name: string) => `${name} ile sesli görüşme`,
  calling: "Aranıyor…",
  ringing: "Çalıyor…",
  connecting: "Bağlanıyor…",
  inCall: "Görüşmede",
  cancelCall: "İptal",
  cancelCallLabel: (name: string) => `${name} kişisine yaptığın aramayı iptal et`,
  hangUp: "Kapat",
  hangUpLabel: (name: string) => `${name} ile görüşmeyi kapat`,
  peerVolumeLabel: (name: string) => `${name} için ses düzeyi`,

  panelLabel: "Sesli görüşme",
  panelPlace: "Doğrudan mesaj",
  panelEnd: "Bitir",
  panelCalling: (name: string) => `${name} aranıyor…`,
  panelRinging: (name: string) => `${name} kişisinde çalıyor…`,
  panelConnecting: (name: string) => `${name} ile bağlanılıyor…`,
  panelInCall: (name: string) => `${name} ile görüşmedesin`,
  openConversation: (name: string) => `${name} ile konuşmayı aç`,

  callLine: (outcome, direction, length): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Görüşme, ${length}`;
      case "missed":
        return "Cevapsız arama";
      case "no_answer":
        return "Cevap verilmedi";
      case "declined":
        return incoming ? "Reddettin" : "Reddedildi";
      case "busy":
        return incoming ? "Görüşmedeyken gelen cevapsız arama" : "Meşgul";
      case "unavailable":
        return "Ulaşılamadı";
      case "cancelled":
        return "İptal edildi";
      case "answered_elsewhere":
        return "Başka bir cihazda yanıtlandı";
      case "failed":
        return "Görüşme başarısız oldu";
    }
  },

  noticeBusyIncoming: (name: string) => `${name} sen görüşmedeyken aradı`,
  noticeNoAnswer: (name: string) => `${name} cevap vermedi`,
  noticeDeclined: (name: string) => `${name} aramayı reddetti`,
  noticeBusy: (name: string) => `${name} başka bir görüşmede`,
  noticeUnavailable: (name: string) => `${name} şu anda ulaşılamıyor`,
  noticeMissed: (name: string) => `Cevapsız arama: ${name}`,
  noticeFailed: (name: string) => `${name} ile görüşme beklenmedik şekilde sona erdi`,
  noticeAnsweredElsewhere: "Aramayı başka bir cihazda yanıtladın",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `${channel} kanalındaki ses görüşmesi bitti: artık ${space} içinde değilsin.`,
  noticeVoiceLostChannel: (channel: string) =>
    `${channel} kanalındaki ses görüşmesi bitti: kanal artık kullanılamıyor.`,
  noticeVoiceLost: (channel: string) => `${channel} kanalındaki ses görüşmesi bitti.`,
  noticeVoiceLostUnknown: "Ses görüşmesi bitti.",
  noticeAudioDeviceLost:
    "Mikrofonun veya hoparlörün çalışmayı bıraktı. Görüşme sürüyor; cihaz geri gelince yeniden bağlanır.",
  noticeAudioDeviceFallback:
    "Ses cihazın kayboldu. Geri gelene kadar sistemin varsayılan cihazı kullanılıyor.",
  noticeAudioDeviceBack: "Ses cihazın geri geldi.",

  askLeaveAndCall: (channel: string, name: string) =>
    `${channel} kanalından ayrılıp ${name} kişisini aramak ister misin?`,
  askHangUpAndCall: (current: string, name: string) =>
    `${current} ile görüşmeyi kapatıp ${name} kişisini aramak ister misin?`,
  askCancelAndCall: (current: string, name: string) =>
    `${current} kişisine yaptığın aramayı iptal edip ${name} kişisini aramak ister misin?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `${caller} kişisinden gelen aramayı reddedip ${name} kişisini aramak ister misin?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `${channel} kanalından ayrılıp, ${caller} kişisinden gelen aramayı reddedip ${name} kişisini aramak ister misin?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `${name} kişisine yaptığın aramayı iptal edip ${channel} kanalına katılmak ister misin?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `${name} ile görüşmeyi kapatıp ${channel} kanalına katılmak ister misin?`,
  askStopStreamAndMove: (channel: string) =>
    `Başka kanala geçmek yayınını durdurur. ${channel} kanalına geçmek ister misin?`,
  askDescriptionStopStream: "Bu ses kanalından ayrıldığında ekran paylaşımın sona erer.",
  askAlsoStopsStream: "Ekran paylaşımın da durur.",
  askDescriptionLeave: (channel: string) =>
    `Aynı anda tek bir görüşmede olabilirsin. Önce ${channel} kanalından ayrılırsın.`,
  askDescriptionHangUp: (current: string) =>
    `Aynı anda tek bir görüşmede olabilirsin. Önce ${current} ile görüşme sona erer.`,
  askDescriptionCancel: (current: string) =>
    `Aynı anda tek bir görüşmede olabilirsin. Önce ${current} kişisine yaptığın arama iptal edilir.`,
  askDescriptionDecline: (caller: string) =>
    `Aynı anda tek bir görüşmede olabilirsin. Önce ${caller} kişisinden gelen arama reddedilir.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `Aynı anda tek bir görüşmede olabilirsin. Önce ${channel} kanalından ayrılırsın ve ${caller} kişisinden gelen arama reddedilir.`,
  confirmLeaveAndCall: "Ayrıl ve ara",
  confirmHangUpAndCall: "Kapat ve ara",
  confirmCancelAndCall: "İptal et ve ara",
  confirmDeclineAndCall: "Reddet ve ara",
  confirmLeaveDeclineAndCall: "Ayrıl, reddet ve ara",
  confirmCancelAndJoin: "İptal et ve katıl",
  confirmHangUpAndJoin: "Kapat ve katıl",
  confirmStopStreamAndMove: "Yayını durdur ve geç",
  unknownChannel: "bu ses kanalı",
  askChanged: "Sen karar verirken görüşmen değişti. Yeniden dene.",
  endFailed: "Mevcut görüşme sona ermedi. Yeniden dene.",
  ringGone: "Sen yanıtlamadan arama sona erdi.",

  endsCall: (channel: string | null) =>
    channel === null
      ? "Bu, görüşmeni bitirir."
      : `Bu, ${channel} kanalındaki görüşmeni bitirir.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "Bu, görüşmeni bitirir ve yayınını durdurur."
      : `Bu, ${channel} kanalındaki görüşmeni bitirir ve yayınını durdurur.`,
  endsCallWith: (name: string) => `Bu ayrıca ${name} ile görüşmeni de bitirir.`,
  declinesCallFrom: (name: string) => `Bu ayrıca ${name} kişisinden gelen aramayı da reddeder.`,
  stopsWatching: (name: string) =>
    `Bu ayrıca ${name} kişisinden izlediğin yayını da durdurur.`,

  notificationTitle: (name: string) => `${name} kişisinden gelen arama`,
  notificationTitleHidden: "Gelen arama",
  notificationBody: "Yanıtlamak veya reddetmek için Yappers'ı aç.",

  errorMessage: (code: string): string => {
    switch (code) {
      case "already_in_call":
        return "Zaten bir görüşmedesin. Önce onu bitir.";
      case "dm_call_not_a_contact":
        return "Yalnızca arkadaş olduğun kişileri arayabilirsin.";
      case "dm_call_network_unavailable":
      case "friend_network_unavailable":
        return "Görüşmeler için bağlantı gerekir; Yappers şu anda bağlı değil.";
      case "dm_call_unavailable":
        return "Görüşmeler şu anda kullanılamıyor. Biraz sonra yeniden dene.";
      case "dm_call_state_changed":
        return "Görüşmenin durumu değişti. Yeniden dene.";
      case "dm_call_unknown":
      case "dm_call_invalid_id":
        return "Bu görüşme sona erdi.";
      case "dm_call_not_in_call":
        return "Değiştirilecek bir görüşme yok.";
      default:
        return "Görüşme tamamlanamadı.";
    }
  },
};
