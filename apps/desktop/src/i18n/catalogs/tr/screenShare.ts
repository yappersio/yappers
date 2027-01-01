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
  // The app's own source picker (Windows).
  chooseScreen: "Bir ekran seç",
  chooseWindow: "Bir pencere seç",
  noScreens: "Paylaşılacak ekran bulunamadı.",
  noWindows: "Paylaşılacak pencere yok. Önce paylaşmak istediğin uygulamayı aç.",
  screenNumber: (number: number) => `Ekran ${number}`,
  sourceMinimized: "Paylaşmak için önce pencereyi geri yükle",
  shareBusy: "Ekranını zaten paylaşıyorsun.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Paylaş",
  qualityLabel: "Yayın kalitesi",
  qualityHint: "Değişiklik canlı uygulanır; yayın sürer.",
  previewLabel: "Paylaştığının önizlemesi",
  sharing: "Paylaşılıyor",
  showShareDetails: "Paylaşım ayrıntılarını göster",
  hideShareDetails: "Paylaşım ayrıntılarını gizle",
  watchingShort: (count: number) => `${count} izliyor`,
  watchingCount: (count: number) =>
    count === 0
      ? "Henüz kimse izlemiyor"
      : count === 1
        ? "1 kişi izliyor"
        : `${count} kişi izliyor`,
  viewersLabel: "Kimler izliyor",
  viewersTitle: "Ekranını izleyenler",
  viewersEmpty: "Henüz kimse yok. Aramadakiler “İzle”ye basabilir.",
  viewersClose: "İzleyenler listesini kapat",
  watchingInCall: "Aramada izleniyor",
  stats: "İstatistikler",
  statsClose: "İstatistikleri kapat",
  statsEmpty: "Henüz sayı yok; 10 saniyede bir gelir.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Ana" : "Düşük"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Yakalama ${fps} fps · ${delivered} (istenen ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Kodlama ${fps} fps (${repeated} tekrar) · ${ms} ms`,
  statsSent: (fps: number) => `Gönderilen ${fps} fps`,
  nativeCapture: "Yerleşik ekran yakalama",
  nativeCaptureHint:
    "Pencereleri ve oyunları akıcı paylaşır. Bu bilgisayarda ekran paylaşımı çalışmazsa kapat.",
  nativeCaptureFailed: "Ayar değiştirilemedi. Yeniden dene.",
  statsPathPage: "Yakalama: uygulamanın sayfasında",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Yakalama: yerleşik, ${
      way === "monitor" ? "tüm ekran" : way === "crop" ? "ekranından kesilen pencere" : "pencere"
    } · ${encoder === "hardware" ? "GPU" : "yazılım"} kodlayıcı`,
  statsBitrate: (mbit: string, bpp: string) => `Bit hızı ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Anahtar kareler ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `Düşen ${total} (kodlayıcı ${encoder}, ardışık düzen ${pipeline}, bilgisayar ${host})`,

  // The Go Live modal.
  goLiveTitle: "Go Live",
  goLiveIn: (place: string) => `Ekranını ${place} içindeki herkesle paylaş.`,
  goLiveWith: (name: string) => `Ekranını ${name} ile paylaş.`,
  goLiveHere: "Ekranını bu aramadaki herkesle paylaş.",
  whatToShare: "Ne paylaşılsın",
  screen: "Ekran",
  screenDescription: "Ekranlarından birinin tamamı",
  window: "Pencere",
  windowDescription: "Yalnızca bir uygulamanın penceresi",
  screenOrWindow: "Ekran ya da pencere",
  screenOrWindowDescription: "Sonra sistem hangisi olduğunu sorar",
  windowTipLead: "Pencere paylaşımı",
  windowTipLabel: "Pencere paylaşımı",
  windowTip:
    "Üstü kapalı ya da simge durumundaki bir pencere yavaş güncellenebilir. Görünür tut ya da tüm ekranı paylaş.",
  videoDevice: "Video cihazı",
  videoDeviceDescription: "Bir kameranın ya da OBS'nin görüntüsü",
  videoDeviceTipLead: "Yayınlanacak cihaz",
  videoDeviceTipLabel: "Video cihazları hakkında",
  videoDeviceTip: "Bir kamera ya da sanal kamera, örneğin OBS Virtual Camera.",
  deviceLabel: "Cihaz",
  deviceUnnamed: (place: number) => `Kamera ${place}`,
  noVideoDevice: "Video cihazı bulunamadı",
  resolution: "Çözünürlük",
  resolutionName: (resolution: "p360" | "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p360":
        return "360p";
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
  bestFor: "En uygun",
  smoothMotion: "Akıcı hareket",
  sharpText: "Net yazı",
  directViewers: (count: number) =>
    count === 1
      ? "Bağlantın bu kalitede 1 izleyiciye doğrudan yetiyor."
      : `Bağlantın bu kalitede yaklaşık ${count} izleyiciye doğrudan yetiyor.`,
  directViewersMore: "Diğerleri yayını başka izleyiciler üzerinden alır.",
  directViewersNone:
    "Bağlantın bu kaliteye yetmiyor. Daha düşük bir kalite seç.",
  privacyMode: "Gizli mod: daha az izleyici",
  privacyModeHint:
    "Yalnızca aktarma sunucusu üzerinden; en çok 1080p ve 30 fps.",
  onlyThisCall: "Yalnızca bu aramadakiler izleyebilir.",
  pickerNextDevice: "Yayın seçtiğin cihazla başlar.",
  pickerNextSystem: "Sonra sistem hangi ekranı ya da pencereyi paylaşacağını sorar.",
  pickerNextScreen: "Sonra sistem hangi ekranı paylaşacağını sorar.",
  pickerNextWindow: "Sonra sistem hangi pencereyi paylaşacağını sorar.",
  includeSound: "Sesi de paylaş",
  includeSoundHint: "Yappers dışındaki tüm bilgisayar sesleri",
  goLive: "Go Live",
  goLiveWorking: "Seçimin bekleniyor…",
  noQualityOffered: "Bu cihaz ekran paylaşımını desteklemiyor.",
  loadingSettings: "Paylaşım seçenekleri yükleniyor…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Bu cihaz bu kalitede paylaşım yapamıyor. Daha düşük bir kalite seç.";
    }
    if (reason === "capture_failed") {
      return "Ekran alınamadı. Sistem ayarlarında Yappers'a ekran kaydı izni ver.";
    }
    return commandErrorMessage("tr", code, "screenShare.startFailure");
  },
  changeSourceFailed: "Yeni kaynak paylaşılamadı. Yayın eski kaynakla sürüyor.",
  captureDenied: "Sistem Ayarları > Gizlilik > Ekran Kaydı'nda Yappers'a izin ver.",
  deviceDenied: "Sistem ayarlarında Yappers'ın kameraya erişmesine izin ver.",
  deviceFailed: "Bu video cihazı açılamadı. Onu kullanan diğer uygulamaları kapat ya da başka bir cihaz seç.",
  openSettings: "Ayarları aç",
  soundBlocked:
    "İzleyenlere ses gitmiyor. Sistem Ayarları'nda sistem sesi kaydına izin ver.",
  qualityFailed: "Yayındayken bu kalite kullanılamıyor.",
  soundFailed: "Ses değiştirilemedi. Yayın olduğu gibi sürüyor.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (
    reason: "listen_standing" | "app_locked" | "source_closed" | "encoder_failed" | "capture_failed",
  ) => commandErrorMessage("tr", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: "capture_limited" | "viewer_skips" | "path_pressure" | "relay_pressure" | "relay_budget"): string => {
    switch (notice) {
      case "capture_limited":
        return "Bu cihazda ekran yakalama veya kodlama aksıyor.";
      case "viewer_skips":
        return "Bir izleyici atlanan kareler bildirdi. Kalite düşürüldü.";
      case "path_pressure":
        return "Video aktarımında yoğunluk var. Kalite düşürüldü.";
      case "relay_pressure":
        return "Aktarma yolunda yoğunluk var. Kalite düşürüldü.";
      case "relay_budget":
        return "Sunucu sınırı: kalite düşürüldü";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Canlı",
  liveBadgeLabel: (name: string) => `${name} canlı yayında`,
  youAreSharing: "Paylaşıyorsun",
  startedSharing: (name: string) => `${name} ekranını paylaşmaya başladı`,
  watch: "İzle",
  watchLabel: (name: string) => `${name} kişisinin ekranını izle`,
  watchingNow: (name: string) => `${name} izleniyor`,
  stopWatching: "İzlemeyi bırak",
  stopWatchingLabel: (name: string) => `${name} kişisinin ekranını izlemeyi bırak`,
  openStage: "Yayını aç",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Yayına bağlanılıyor…",
  fullScreen: "Tam ekran",
  exitFullScreen: "Tam ekrandan çık",
  streamVolume: "Yayın sesi",
  streamVolumeValue: (percent: number) => `%${percent}`,
  muteStream: "Yayının sesini kapat",
  unmuteStream: "Yayının sesini aç",
  streamVolumeFailed: "Yayın sesi kaydedilemedi.",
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
  streamEndedBeforeWatch: "Yayın sen izleyemeden bitti",

  // DM aramasında kamera.
  camera: "Kamera",
  cameraOn: "Kamerayı aç",
  cameraOff: "Kamerayı kapat",
  flipCamera: "Kamerayı çevir",
  selfCameraLabel: "Kameran",
  cameraDenied: "Kamera izni verilmedi",
  cameraFailed: "Kamera açılamadı",
  cameraNotAllowed: "Burada kamera açamazsın",
  cameraBackground: "Arka planda kamera kapandı",
  cameraFallback: "Seçtiğin kamera bağlı değil. Varsayılan kamera kullanılıyor.",

  // Settings > Voice.
  helpRelay: "Arama ve yayınları aktar",
  helpRelayHint:
    "Bağlantın yettiğinde aramaları ve yayınları başkalarına aktarır. Gizli modda kapalı.",
  helpRelayFailed: "Bu ayar kaydedilemedi.",
  // Drawing on a shared screen.
  draw: "Çiz",
  drawAsked: "İstendi…",
  drawPenOn: "Çizmeyi bırak",
  drawPenOff: "Yeniden çiz",
  drawRequest: (name: string) => `${name} ekranında çizmek istiyor`,
  drawAllow: "İzin ver",
  drawDecline: "Reddet",
  drawDeclined: "Çizim isteğin reddedildi",
  drawExpired: "Çizim isteğine yanıt gelmedi",
  drawRevoked: "Artık bu ekranda çizemezsin",
  drawStop: (name: string) => `${name} çizmeyi bıraksın`,
  drawLayer: "Paylaşılan ekranda çizim",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Ekranında izni olanlar",
  permissionDraw: "Çizebilir",
  permissionControl: "Kontrol edebilir",
  permissionStop: "Durdur",

  // Ekran paylaşımında uzaktan kontrol.
  controlRequest: "Kontrol iste",
  controlAsked: "İstendi…",
  controlStop: "Kontrolü bırak",
  controlStopNamed: (name: string) => `${name} kontrol etmeyi bıraksın`,
  controlDeclined: "Kontrol isteğin reddedildi",
  controlExpired: "Kontrol isteğine yanıt gelmedi",
  controlRevoked: "Artık bu ekranı kontrol edemezsin",
  controlActive: (name: string) => `${name} kontrol ediyor`,
  controlYou: "Ekranı sen kontrol ediyorsun",
  controlLayer: "Paylaşılan ekranı kontrol ediyorsun. Durdurmak için Escape'e iki kez bas.",
  controlKeyboard: "Klavye",
  controlGlow: "Biri kontrol ederken parıltı göster",
  controlGlowHint: "Kontrol edilen ekranı yumuşak bir çerçeve işaretler. Durdur düğmesi her durumda kalır.",
  controlRequestTitle: (name: string) =>
    `${name} farenin ve klavyenin kontrolünü istiyor.`,
  controlRequestBody:
    "Paylaşılan ekranda masaüstüne tam erişimi olacak ve sistem kısayolları kapalı olsa bile oradaki her uygulamayı ve ayarı açabilecek.",
  controlAllowShortcuts: "Sistem kısayollarına izin ver",
  controlAllowShortcutsHint:
    "Windows tuşu, Alt+Tab ve benzeri sistem kısayolları. Varsayılan olarak kapalı.",
  controlContact: "Kişilerinizde",
  controlNotContact: "Kişilerinizde değil",
  controlAccountCode: (code: string) => `Hesap kodu ${code}`,
  controlUnverified: "Uzaktan kontrol bu platformda henüz kullanılamıyor.",
  controlElevated: "Yappers yönetici olarak çalışıyor. Kontrole izin vermek için normal olarak yeniden başlatın.",
  controlCtrlAltDel: "Ctrl+Alt+Del gönderilemez.",
  controlAllow: "İzin ver",
  controlDecline: "Reddet",
  controlAccessibility:
    "Yappers'a Gizlilik ve Güvenlik → Erişilebilirlik iznini ver, sonra yeniden iste.",
  controlWayland: "Wayland'de kontrol henüz desteklenmiyor.",
  controlFailed: "Bu kontrol isteği yanıtlanamadı.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "Yönetici penceresi kontrol edilemez"
    : "Yappers'ın kendi penceresi kontrol edilemez. Kenara al ya da başka bir pencereye geç.",
  controlEnded: (reason:
    | "released"
    | "revoked"
    | "controller_left"
    | "idle"
    | "flood"
    | "app_locked"
    | "chat_locked"
    | "screen_locked"
    | "share_ended"
    | "replaced"
    | "hotkey"
    | "hook_lost"): string => {
    switch (reason) {
      case "released": return "Kontrol bitti";
      case "revoked": return "Kontrol durduruldu";
      case "controller_left": return "Kontrol eden kişi ayrıldı";
      case "idle": return "10 dakika giriş olmadığı için kontrol bitti";
      case "flood": return "Kontrol bitti: çok fazla giriş";
      case "app_locked": return "Kontrol bitti: uygulama kilitlendi";
      case "chat_locked": return "Kontrol bitti: sohbet kilitlendi";
      case "screen_locked": return "Kontrol bitti: ekran kilitlendi";
      case "share_ended": return "Kontrol yayınla birlikte bitti";
      case "replaced": return "Kontrolü başka biri aldı";
      case "hook_lost": return "Kontrol sona erdi: giriş kancaları yanıt vermeyi durdurdu";
      case "hotkey": return "Kontrol acil kısayolla bitti";
    }
  },
};
