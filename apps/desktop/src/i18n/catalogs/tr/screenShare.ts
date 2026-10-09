// Turkish catalog mirror of ../en/screenShare.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const screenShareMessages: MessageCatalog["screenShare"] = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Ekranı paylaş",
  shareScreenHint: "Ekranını ya da bir pencereyi bu görüşmedeki herkese göster",
  panelLabel: "Ekran paylaşımı",
  liveNow: "Yayındasın",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Durdur",
  stopLabel: "Ekran paylaşımını durdur",
  changeSource: "Kaynağı değiştir",
  changeSourceLabel: "Paylaşmak için başka bir ekran ya da pencere seç",
  quality: "Kalite",
  qualityLabel: "Yayın kalitesi",
  qualityHint: "Sen değiştirirken yayın sürer; izleyenler yeni bir görüntü alır.",
  previewLabel: "Paylaştığının önizlemesi",
  watchingShort: (count: number) => `${count} izliyor`,
  watchingCount: (count: number) =>
    count === 0
      ? "Henüz kimse izlemiyor"
      : count === 1
        ? "1 kişi izliyor"
        : `${count} kişi izliyor`,
  viewersLabel: "Kimler izliyor",
  viewersTitle: "Ekranını izleyenler",
  viewersEmpty: "Henüz kimse yok. Bu görüşmedeki kişiler adının yanında İzle düğmesini görür.",
  viewersClose: "İzleyenler listesini kapat",

  // The Go Live modal.
  goLiveTitle: "Yayına başla",
  goLiveIn: (place: string) => `Ekranını ${place} içindeki herkesle paylaş.`,
  goLiveWith: (name: string) => `Ekranını ${name} ile paylaş.`,
  goLiveHere: "Ekranını bu görüşmedeki herkesle paylaş.",
  whatToShare: "Ne paylaşılsın",
  screen: "Ekran",
  screenDescription: "Ekranlarından birinin tamamı",
  window: "Pencere",
  windowDescription: "Yalnızca tek bir uygulamanın penceresi",
  resolution: "Çözünürlük",
  resolutionName: (resolution: "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p720":
        return "720p";
      case "p1080":
        return "1080p";
      case "p1440":
        return "1440p";
      case "source":
        return "Kaynak";
    }
  },
  frameRate: "Kare hızı",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  directViewers: (count: number) =>
    count === 1
      ? "Bağlantın bu kalitede 1 izleyiciyi doğrudan besliyor."
      : `Bağlantın bu kalitede yaklaşık ${count} izleyiciyi doğrudan besliyor.`,
  directViewersMore: "Sonrakiler yayını diğer izleyiciler üzerinden alır.",
  directViewersNone:
    "Bağlantın bu kalitede bir izleyiciyi doğrudan besleyemiyor. Daha düşük bir kalite seç.",
  privacyMode: "Gizlilik kipi: daha az doğrudan izleyici",
  privacyModeHint:
    "Gizlilik kipi her şeyi aktarıcılar üzerinden gönderir; bu yüzden yalnızca 720p ve 1080p, en çok 30 fps ile sunulur.",
  onlyThisCall: "Yalnızca bu görüşmedeki kişiler izleyebilir.",
  pickerNext: (surface: "monitor" | "window") =>
    surface === "window"
      ? "Ardından sistemin hangi pencerenin paylaşılacağını soracak."
      : "Ardından sistemin hangi ekranın paylaşılacağını soracak.",
  includeSound: "Sesi de paylaş",
  includeSoundHint: "Bilgisayarının çaldığı her şey; Yappers'ın kendi sesleri ve konuşmalar hariç",
  soundLabel: "Bilgisayarının çaldığı sesi paylaş",
  goLive: "Yayına başla",
  goLiveWorking: "Seçimin bekleniyor…",
  noQualityOffered: "Bu cihaz paylaşım için video kodlayamıyor.",
  loadingSettings: "Bu cihazın neyi paylaşabildiği kontrol ediliyor…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Bu cihaz bu kalitede paylaşım yapamıyor. Daha düşük bir kalite seç.";
    }
    if (reason === "capture_failed") {
      return "Ekranın yakalanamadı. Sistemin gizlilik ayarlarında Yappers'ın ekranını kaydetmesine izin verildiğini kontrol et.";
    }
    switch (code) {
      case "screen_share_not_in_call":
        return "Önce görüşmeye katıl, sonra yayına başla.";
      case "screen_share_no_speak_standing":
        return "Bu kanalda yayın yapamazsın.";
      case "screen_share_already_live":
        return "Ekranını zaten paylaşıyorsun.";
      case "screen_share_sound_unavailable":
        return "Bilgisayarının sesi yakalanamadı. Sessiz yayına başla ya da tekrar dene.";
      case "screen_share_capture_unavailable":
        return "Ekran paylaşımı için macOS 14 ya da üstü gerekir.";
      case "app_locked":
        return "Yappers kilitli. Önce kilidi aç.";
      default:
        return "Yayına başlanamadı. Tekrar dene.";
    }
  },
  changeSourceFailed: "Yeni kaynak paylaşılamadı. Yayın eski kaynakla sürüyor.",
  captureDenied: "Sistem Ayarları > Gizlilik > Ekran Kaydı'nda Yappers'a izin ver.",
  openSettings: "Ayarları aç",
  soundBlocked:
    "İzleyicilere ses gitmiyor. Sistem Ayarları'nda Yappers'ın sistem sesini kaydetmesine izin ver.",
  qualityFailed: "Yayındayken bu kalite kullanılamıyor.",
  soundFailed: "Ses değiştirilemedi. Yayın olduğu gibi sürüyor.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (
    reason: "listen_standing" | "app_locked" | "source_closed" | "encoder_failed" | "capture_failed",
  ) => {
    switch (reason) {
      case "listen_standing":
        return "Bu kanalda yayın yapamazsın.";
      case "app_locked":
        return "Ekran paylaşımın uygulama kilidi yüzünden durduruldu.";
      case "source_closed":
        return "Paylaşılan pencere kapatıldığı için yayının durdu.";
      case "encoder_failed":
        return "Bu cihazın video kodlayıcısı bozulduğu için yayının durdu.";
      case "capture_failed":
        return "Ekran yakalama durdu, yayının bitti.";
    }
  },
  shareNotice: (notice: "slow_upload" | "relay_budget"): string => {
    switch (notice) {
      case "slow_upload":
        return "Bağlantın yavaş: kalite düşürüldü";
      case "relay_budget":
        return "Aktarıcıdan izleyenler sınırlı: kalite düşürüldü";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Canlı",
  liveBadgeLabel: (name: string) => `${name} canlı yayında`,
  youAreLive: "Yayındasın",
  watch: "İzle",
  watchLabel: (name: string) => `${name} kişisinin ekranını izle`,
  watchHint: "Bu yayını izle",
  isSharing: (name: string) => `${name} ekranını paylaşıyor`,
  watchingNow: (name: string) => `${name} izleniyor`,
  stopWatching: "İzlemeyi bırak",
  stopWatchingLabel: (name: string) => `${name} kişisinin ekranını izlemeyi bırak`,
  openStage: "Yayını aç",
  blockedNoWatch: "Onu engellediğin için yayını gösterilmiyor.",

  // The stream stage.
  stageLabel: (name: string) => `${name} kişisinin ekranı`,
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  viewportLabel: (name: string) => `${name} kişisinin paylaşılan ekranı`,
  connecting: "Yayına bağlanılıyor…",
  fullScreen: "Tam ekran",
  exitFullScreen: "Tam ekrandan çık",
  streamVolume: "Yayın sesi",
  streamVolumeValue: (percent: number) => `%${percent}`,
  muteStream: "Yayının sesini kapat",
  unmuteStream: "Yayının sesini aç",
  streamVolumeFailed: "Yayın sesi kaydedilemedi.",
  fullScreenHint: "Tam ekrandan çıkmak için çift tıkla ya da Esc'ye bas",
  stripLabel: "Bu görüşmede",
  dismissEnded: "Kapat",
  viewerNotice: (notice: "reconnecting" | "catching_up"): string => {
    switch (notice) {
      case "reconnecting":
        return "Yayına yeniden bağlanılıyor…";
      case "catching_up":
        return "Bağlantı zayıf: yayına yetişiliyor";
    }
  },
  watchEnded: (
    reason:
      | "stream_ended"
      | "full"
      | "not_live"
      | "unsupported_codec"
      | "unavailable"
      | "link_lost"
      | "blocked"
      | "app_locked"
      | "decode_failed",
  ): string => {
    switch (reason) {
      case "stream_ended":
      case "not_live":
        return "Yayın sona erdi";
      case "full":
        return "Bu yayın dolu. Biraz sonra tekrar dene.";
      case "unsupported_codec":
        return "Bu cihaz bu yayını oynatamıyor";
      case "unavailable":
        return "Bu yayın şu an sana açık değil";
      case "link_lost":
        return "Yayınla bağlantı koptu";
      case "blocked":
        return "Bu kişiyi engellediğin için yayınını izleyemezsin";
      case "decode_failed":
        return "Bu cihaz yayının kodunu çözmeyi bıraktı. Tekrar izlemeyi dene.";
      case "app_locked":
        return "İzleme uygulama kilidi yüzünden durduruldu";
    }
  },
  watchFailure: (code: string): string => {
    switch (code) {
      case "screen_share_not_in_call":
        return "Önce görüşmeye katıl, sonra izle.";
      case "screen_share_sharer_unreachable":
        return "Yayın için ona ulaşılamadı. Biraz sonra tekrar dene.";
      case "screen_share_blocked":
        return "Bu kişiyi engellediğin için yayınını izleyemezsin.";
      case "screen_share_own_stream":
        return "Bu senin kendi yayının.";
      case "screen_share_already_watching":
        return "Zaten bir yayın izliyorsun.";
      case "app_locked":
        return "Yappers kilitli. Önce kilidi aç.";
      default:
        return "Yayın açılamadı. Tekrar dene.";
    }
  },
  streamEndedBeforeWatch: "Yayın, izleyemeden sona erdi",

  // Settings > Voice.
  helpRelay: "Görüşmelerin ve yayınların aktarılmasına yardım et",
  helpRelayHint:
    "Bağlantın elverdiğinde görüşmeleri ve yayınları başkalarına ilet. Yalnızca almak için bunu kapat. Gizlilik kipinde bu cihaz hiç aktarmaz.",
  helpRelayFailed: "Bu ayar kaydedilemedi.",
};
