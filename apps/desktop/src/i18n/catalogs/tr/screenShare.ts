import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/screenShare.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const screenShareMessages: MessageCatalog["screenShare"] = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Ekranı paylaş",
  panelLabel: "Ekran paylaşımı",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Durdur",
  stopLabel: "Ekran paylaşımını durdur",
  changeSource: "Kaynağı değiştir",
  changeSourceLabel: "Paylaşmak için başka bir ekran ya da pencere seç",
  quality: "Kalite",
  qualityLabel: "Yayın kalitesi",
  qualityHint: "Değiştirirken yayın sürer; izleyenler yeni görüntüyü alır.",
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
  viewersEmpty: "Henüz kimse yok. Bu aramadakiler adının yanında “İzle” düğmesini görür.",
  viewersClose: "İzleyenler listesini kapat",

  // The Go Live modal.
  goLiveTitle: "Yayına başla",
  goLiveIn: (place: string) => `Ekranını ${place} içindeki herkesle paylaş.`,
  goLiveWith: (name: string) => `Ekranını ${name} ile paylaş.`,
  goLiveHere: "Ekranını bu aramadaki herkesle paylaş.",
  whatToShare: "Ne paylaşılsın",
  screen: "Ekran",
  screenDescription: "Ekranlarından birinin tamamı",
  window: "Pencere",
  windowDescription: "Yalnızca bir uygulamanın penceresi",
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
      ? "Bağlantın bu kalitede 1 izleyiciye doğrudan yetiyor."
      : `Bağlantın bu kalitede yaklaşık ${count} izleyiciye doğrudan yetiyor.`,
  directViewersMore: "Diğerleri yayını başka izleyiciler üzerinden alır.",
  directViewersNone:
    "Bağlantın bu kalitede tek izleyiciye bile yetmiyor. Daha düşük bir kalite seç.",
  privacyMode: "Gizlilik modu: daha az doğrudan izleyici",
  privacyModeHint:
    "Gizlilik modunda her şey aktarma sunucusundan geçer; yalnızca 720p ve 1080p, en çok 30 fps.",
  onlyThisCall: "Yalnızca bu aramadakiler izleyebilir.",
  pickerNext: (surface: "monitor" | "window") =>
    surface === "window"
      ? "Sonra sistem hangi pencereyi paylaşacağını sorar."
      : "Sonra sistem hangi ekranı paylaşacağını sorar.",
  includeSound: "Sesi de paylaş",
  includeSoundHint: "Bilgisayarında çalan her şey; Yappers'ın kendi sesleri ve aramalar hariç",
  goLive: "Yayına başla",
  goLiveWorking: "Seçimin bekleniyor…",
  noQualityOffered: "Bu cihaz ekran paylaşımını desteklemiyor.",
  loadingSettings: "Paylaşım seçenekleri yükleniyor…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Bu cihaz bu kalitede paylaşım yapamıyor. Daha düşük bir kalite seç.";
    }
    if (reason === "capture_failed") {
      return "Ekran alınamadı. Sistemin gizlilik ayarlarında Yappers'ın ekran kaydına izin verdiğini kontrol et.";
    }
    return commandErrorMessage("tr", code, "screenShare.startFailure");
  },
  changeSourceFailed: "Yeni kaynak paylaşılamadı. Yayın eski kaynakla sürüyor.",
  captureDenied: "Sistem Ayarları > Gizlilik > Ekran Kaydı'nda Yappers'a izin ver.",
  openSettings: "Ayarları aç",
  soundBlocked:
    "İzleyenlere ses gitmiyor. Sistem Ayarları'nda Yappers'a sistem sesi kaydı izni ver.",
  qualityFailed: "Yayındayken bu kalite kullanılamıyor.",
  soundFailed: "Ses değiştirilemedi. Yayın olduğu gibi sürüyor.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (
    reason: "listen_standing" | "app_locked" | "source_closed" | "encoder_failed" | "capture_failed",
  ) => commandErrorMessage("tr", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: "slow_upload" | "relay_budget"): string => {
    switch (notice) {
      case "slow_upload":
        return "Bağlantın yavaş: kalite düşürüldü";
      case "relay_budget":
        return "Sunucu üzerinden izleyenler sınırlı: kalite düşürüldü";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Canlı",
  liveBadgeLabel: (name: string) => `${name} canlı yayında`,
  youAreLive: "Yayındasın",
  watch: "İzle",
  watchLabel: (name: string) => `${name} kişisinin ekranını izle`,
  isSharing: (name: string) => `${name} ekranını paylaşıyor`,
  watchingNow: (name: string) => `${name} izleniyor`,
  stopWatching: "İzlemeyi bırak",
  stopWatchingLabel: (name: string) => `${name} kişisinin ekranını izlemeyi bırak`,
  openStage: "Yayını aç",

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
  stripLabel: "Bu aramada",
  dismissEnded: "Kapat",
  viewerNotice: (notice: "reconnecting" | "catching_up"): string => {
    switch (notice) {
      case "reconnecting":
        return "Yayına yeniden bağlanılıyor…";
      case "catching_up":
        return "Bağlantı zayıf: yayın toparlanıyor";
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
  ): string => commandErrorMessage("tr", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("tr", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "Yayın, izleyemeden bitti",

  // DM aramasında kamera.
  camera: "Kamera",
  cameraOn: "Kamerayı aç",
  cameraOff: "Kamerayı kapat",
  flipCamera: "Kamerayı çevir",
  selfCameraLabel: "Kameran",
  peerCameraLabel: (name: string) => `${name} kişisinin kamerası`,
  cameraDenied: "Kamera izni verilmedi",
  cameraFailed: "Kamera açılamadı",
  cameraBackground: "Arka planda kamera kapandı",
  screenStoppedForCamera: "Ekran paylaşımı durdu: kamerayla birlikte çalışmaz",
  cameraStoppedForScreen: "Kamera kapandı: ekran paylaşımıyla birlikte çalışmaz",

  // Settings > Voice.
  helpRelay: "Aramaları ve yayınları başkalarına aktar",
  helpRelayHint:
    "Bağlantın yettiğinde aramaları ve yayınları başkalarına aktar. Yalnızca almak için kapat. Gizlilik modunda bu cihaz hiç aktarmaz.",
  helpRelayFailed: "Bu ayar kaydedilemedi.",
};
