import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/voice.ts (see that file's own doc).

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../types";

export const voiceMessages: MessageCatalog["voice"] = {
  joinWithCamera: "Kamerayla katıl",
  joinVideo: "Görüntülü aramaya katıl",
  previousCameras: "Önceki",
  nextCameras: "Sonraki",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Kamerayı büyüt: ${name}`,
  cameraUnfocus: (name: string) => `Kamerayı küçült: ${name}`,
  callPeople: (count: number) => `Aramada ${count} kişi`,

  // Channel list.
  joinChannel: (name: string) => `${name} ses kanalına katıl`,
  connectedChannel: (name: string) => `${name} ses kanalı, bağlı`,
  joiningChannel: (name: string) => `${name} ses kanalına katılınıyor…`,
  participantsLabel: (name: string) => `${name} kanalındakiler`,
  channelActions: (name: string) => `${name} işlemleri`,
  countIn: "içeride",
  joinHint: "Katıl",
  you: "Sen",
  youSuffix: "(sen)",
  youTag: "Sen",
  speaking: "Konuşuyor",
  muted: "Mikrofon kapalı",
  mutedShort: "Mik. sessiz",
  deafened: "Ses kapalı",
  cameraOn: "Kamera açık",
  listening: "Dinliyor",
  linkConnecting: "Bağlanıyor…",
  connectionLostReconnecting: "Bağlantı koptu, yeniden bağlanıyor…",
  linkReconnecting: "Yeniden bağlanıyor…",
  blocked: "Engellendi",
  blockedHint: "Onu engelledin, bu yüzden sesini duymazsın.",

  // Voice stage.
  stageMeta: (count: number) => `Ses · ${count} bağlı`,
  stageMetaHere: (count: number) => `Ses · ${count} kişi burada`,
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `${name} ekranı`,
  watch: "İzle",
  switchStream: "Değiştir",
  ownScreen: "Ekranını paylaşıyorsun",
  screenPaused: "Arama akıcı kalsın diye video duraklatıldı",
  cannotPlay: "Bu cihaz bu videoyu oynatamıyor",
  streamerFull: "Yayıncının bağlantısı şu an daha fazla izleyici kaldıramıyor. Tekrar deneniyor…",
  shownInCallPanel: "Arama panelinde gösteriliyor",
  statsTitle: "Yayın istatistikleri",
  statsReceived: (fps: number) => `Alınan: ${fps} fps`,
  statsDecoded: (fps: number) => `Çözülen: ${fps} fps`,
  statsDelay: (ms: number) => `Gecikme: yaklaşık ${ms} ms`,
  statsDelayUnknown: "Gecikme: ölçülmedi",
  statsFrozen: (count: number, seconds: number) =>
    count === 0 ? "Donma: hiç" : `Donma: ${count} kez, ${seconds} sn`,
  statsPathUnknown: "Yol: ölçülmedi",
  live: "Canlı",
  liveFor: (minutes: number) =>
    minutes === 0 ? "Bir dakikadan az süredir canlı" : `${minutes} dakikadır canlı`,
  inCallFor: (minutes: number) =>
    minutes === 0
      ? "Bir dakikadan az süredir seste"
      : `${minutes} dakikadır seste`,
  stageMetaLoading: "Ses",
  kickerVoice: "Ses",
  participantsError: "Bu kanalda kimlerin olduğu yüklenemedi.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "Bu cihaz",
  pathDirect: "Doğrudan",
  pathDirectRtt: (ms: number) => `Doğrudan · ${ms} ms`,
  pathRelayed: "Sunucu üzerinden",
  pathRelayedRtt: (ms: number) => `Sunucu üzerinden · ${ms} ms`,
  pathRelayShort: "Sunucu",
  viaRelay: "Aktarma ile",
  emptyTitle: "Henüz kimse yok.",
  emptyDescription: "Başlamak için katıl.",
  joinVoice: "Sese katıl",
  callControls: "Ses kontrolleri",
  leaveShort: "Çık",

  // Voice session (context column).
  sessionTitle: "Ses oturumu",
  sessionPeople: (count: number) => `${count} kişi`,
  linksTitle: "Bağlantılar",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "bağlı",
  perPeerHeading: "Kişi başına",
  yourAudioHeading: "Senin sesin",
  latencyKey: "Gecikme",
  nodeLabel: (code: string) => `D\u00dc\u011e\u00dcM ${code}`,
  connectionHeading: "Bağlantı",
  audioHeading: "Ses",
  joinedAt: (time: string) => `Katıldı: ${time}`,

  // Şifreleme ifadeleri (sahip kararı 2026-09-26): kavramların çizdiği yerde, yalnızca doğruysa.

  // Voice panel.
  panelLabel: "Ses",
  connected: "Ses bağlandı",
  joining: "Bağlanıyor…",
  connectedNoAudio: "Ses olmadan bağlı",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Ses sahnesini aç`,
  pttShort: "Bas-konuş",
  pingLabel: (ms: number) => `Bu aramadaki en yüksek gecikme: ${ms} ms`,
  pingHint: "Bu aramadaki en yüksek gecikme.",
  mute: "Mikrofonu kapat",
  deafen: "Sesi kapat",
  settings: "Ses ayarları",
  closeSettings: "Ses ayarlarını kapat",
  pushToTalkHint: (key: string) => `Bas-konuş: ${key} tuşunu basılı tut`,
  transmitting: "Yayında",
  retryMedia: "Tekrar dene",
  openSettings: "Ayarları aç",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => `${count} kişiye ses aktarılıyor`,
  tryAnotherRoute: "Başka bir yol dene",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Burası dolu (75 kişi).";
      case "full_capacity":
        return "Bu arama şu an daha fazla kişi alamıyor.";
      case "needs_update":
        return "Daha fazla kişi için buradaki biri Yappers'ı güncellemeli.";
      case "struggling":
        return "Bağlantın zorlanıyor: aynı anda daha az kişiyi duyuyorsun.";
      case "reconnecting":
        return "Ses yeniden bağlanıyor…";
      case "links_down":
        return "Yeniden bağlanıyor…";
      case "connection_lost":
        return "Arama bitti: bağlantı koptu";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("tr", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("tr", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Giriş cihazı",
  outputDevice: "Çıkış cihazı",
  cameraDevice: "Kamera",
  systemDefault: "Sistem varsayılanı",
  systemDefaultIs: (name: string) => `Sistem varsayılanı · ${name}`,
  systemDefaultNoMicrophone: "Sistem varsayılanı · mikrofon yok",
  noMicrophone: "Mikrofon yok",
  defaultDevice: (name: string) => `${name} (varsayılan)`,
  unnamedDevice: "Adsız cihaz",
  unavailableDevice: "Kullanılamayan cihaz",
  unavailableDeviceHint: "Bu cihaz bağlı değil. Başka bir cihaz seç.",
  devicesLoading: "Ses cihazları yükleniyor…",
  devicesUnavailable: "Ses cihazları listelenemiyor",
  inputMode: "Giriş modu",
  voiceActivity: "Ses etkinliği",
  pushToTalk: "Bas-konuş",
  pushToTalkKey: "Bas-konuş tuşu",
  pushToTalkKeyHint: "Düğmeye bas, sonra konuşurken basılı tutacağın tuşa bas.",
  pushToTalkOff: "Tuş için önce “Bas-konuş”u seç.",
  recordKey: "Bir tuş seç",
  recordingKey: "Bir tuşa bas… (Esc iptal eder)",
  clearKey: "Temizle",
  globalShortcut: "Başka uygulamada da çalışsın",
  globalShortcutHint: "Bu sırada diğer uygulamalar bu tuşu kullanamaz.",
  globalShortcutActive: "Sesteyken her uygulamada çalışır.",
  globalShortcutFailed: (key: string) =>
    `${key} tüm uygulamalara atanamadı; yalnızca Yappers'ta çalışır. Başka tuş seç.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Shift",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Space":
        return "Boşluk";
      case "Enter":
      case "NumpadEnter":
        return "Enter";
      case "Tab":
        return "Sekme";
      case "Backspace":
        return "Geri silme";
      case "CapsLock":
        return "Büyük harf kilidi";
      case "Insert":
        return "Ekle";
      case "Delete":
        return "Sil";
      case "Home":
        return "Başa";
      case "End":
        return "Sona";
      case "PageUp":
        return "Sayfa yukarı";
      case "PageDown":
        return "Sayfa aşağı";
      case "ArrowUp":
        return "Yukarı ok";
      case "ArrowDown":
        return "Aşağı ok";
      case "ArrowLeft":
        return "Sol ok";
      case "ArrowRight":
        return "Sağ ok";
      default:
        return fallback;
    }
  },

  // Kişi başına ses seviyesi (deneme turu 1, T12): bir ses katılımcısının menüsü. Yalnızca bu
  // cihazda tutulur; karşı taraf bilmez.
  participantActions: (name: string) => `${name} işlemleri`,
  viewProfile: "Profili görüntüle",
  participantVolume: "Ses düzeyi",
  participantVolumeValue: (percent: number) => `%${percent}`,
  muteForMe: "Benim için sessize al",
  unmuteForMe: "Benim için sesini aç",
  mutedForMe: "Senin için sessizde",
  volumeNotKept: "Ses düzeyi şimdilik geçerli ama bu cihaza kaydedilemedi.",
  volumeRefused: "Ses düzeyi değiştirilemedi.",

  // Yapay zekâ gürültü engelleme ve mikrofon testi (deneme turu 1, T17 ve T27), ses ayarlarında.
  aiNoiseSuppression: "Akıllı gürültü engelleme",
  aiNoiseSuppressionHint:
    "Klavye, vantilatör gibi gürültüleri bu cihazda temizler.",
  systemEcho: "Diğer uygulamaların sesini temizle",
  systemEchoHint:
    "Bu bilgisayarda çalan müzik ve videolar mikrofonundan karşıya gitmez. Mac bir kez izin ister.",
  micTestTitle: "Mikrofon testi",
  micTestDescription:
    "Mikrofonunu denemek için konuş. Hiçbir şey gönderilmez.",
  micLevel: "Giriş düzeyi",
  micTestStarting: "Mikrofon başlatılıyor…",
  micTestListening: "Mikrofonun dinleniyor.",
  micTestInCall: "Sestesin; gösterge oradaki mikrofonunu gösterir.",
  micTestMuted: "Mikrofonun kapalı; hiçbir şey gitmez.",
  micTestFailed: "Mikrofon testi ses cihazlarını açamadı.",
  inputSensitivity: "Giriş duyarlılığı",
  inputSensitivityHint:
    "Çizginin altındaki sesler gitmez. Kapalıyken her şey gider.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Kapalı" : `%${percent}`),
  hearMyself: "Kendimi duy",
  hearMyselfHint:
    "Mikrofonunu başkalarının duyacağı gibi duy. Yankı olmasın diye kulaklık tak.",
  hearMyselfInCall: "Sesteyken kullanılamaz.",

  soundboard: {
    open: "Ses paneli",
    notAllowed: "Rolün burada ses panelini kullanmana izin vermiyor.",
    packs: "Ses paketleri",
    tabSpace: "Bu Space",
    tabGroup: "Bu grup",
    tabDefault: "Varsayılan",
    tabFavourites: "Favoriler",
    thisSpace: "bu Space",
    thisGroup: "bu grup",
    sharedIn: (place: string) => `${place} içindeki herkesle paylaşılır`,
    defaultHint: "Yerleşik sesler, herkes için aynı",
    favouritesHint: "Yıldızladığın sesler. Bu listeyi yalnızca sen görürsün.",
    addingTo: (place: string) => `Eklenecek yer: ${place}. Oradaki herkes çalabilir.`,
    addTo: (place: string) => `Ses ekle: ${place}`,
    tabPersonal: "Seslerim",
    personalHint: "Kendi seslerin. Her Space'te ve aramada çalar.",
    personalOff: "Bu Space kişisel sesleri kapattı.",
    addingToPersonal: "Eklenecek yer: Seslerim. Her Space'te ve aramada çalabilirsin.",
    addToPersonal: "Ses ekle: Seslerim",
    emptyPersonal: "Henüz kendi sesin yok",
    emptyPersonalHint: "Bir tane ekle, her Space'te ve aramada çal.",
    personalUnreachable: "Bu sesi tutan cihaza ulaşılamadı",
    personalRemoveDetail: "Tüm cihazlarındaki Seslerim'den kaldırılır.",
    personalSwitch: "Üyeler kendi seslerini çalabilir",
    personalSwitchHint: "Üyelerin Seslerim'deki sesleri bu Space'in ses kanallarında çalar. Yalnızca bu Space'in seslerine ve varsayılan pakete izin vermek için kapat.",
    search: "Seslerde ara",
    clearSearch: "Aramayı temizle",
    noMatches: "Eşleşen ses yok.",
    mute: "Ses panelini sessize al",
    unmute: "Ses panelinin sesini aç",
    volume: "Ses paneli düzeyi",
    volumeValue: (percent: number) => `%${percent}`,
    manage: "Sesleri yönet",
    more: "Ses paneli seçenekleri",
    credits: "Ses künyesi",
    backToSounds: "Seslere dön",
    creditOriginal: "Özgün çalışma, CC0",
    grid: "Sesler",
    play: (name: string) => `Çal: ${name}`,
    preview: (name: string) => `Önce dinle: ${name}`,
    stopPreview: (name: string) => `${name} önizlemesini durdur`,
    favourite: (name: string) => `Favorilere ekle: ${name}`,
    unfavourite: (name: string) => `Favorilerden çıkar: ${name}`,
    seconds: (value: string) => `${value} sn`,
    comingSoon: "Yakında",
    notDownloaded: "Bu cihazda henüz yok. İndirmek için bas.",
    downloading: "İniyor",
    notEveryone: "Bu aramadaki herkes erişemiyor",
    playing: "Çalıyor",
    wait: (seconds: number) => `${seconds} sn bekle`,
    otherSpaceSound: "Başka bir Space'ten ses",
    unknownSound: "bir ses",
    someone: "Biri",
    emptySpace: "Bu Space'te henüz ses yok",
    emptyGroup: "Bu grupta henüz ses yok",
    emptyFavourites: "Henüz favori yok",
    emptyFavouritesHint: "Bir sesi burada tutmak için yıldızla.",
    loadFailed: "Paket yüklenemedi",
    retry: "Tekrar dene",
    played: (name: string, sound: string) => `${name} çaldı: ${sound}`,
    youPlayed: (sound: string) => `Çaldın: ${sound}`,
    mutedChip: "Sessizde",
    unmuteAction: "Sesi aç",
    mutedToast: "Ses paneli sessizde",
    unmutedToast: "Ses panelinin sesi açık",
    peopleSounds: "Kişilerin sesleri",
    peerVolume: "Ses paneli düzeyi",
    peerMute: "Seslerini sessize al",
    peerUnmute: "Seslerini aç",
    peerVolumeOf: (name: string) => `${name} için ses düzeyi`,
    peerMuteOf: (name: string) => `${name} kişisinin seslerini sessize al`,
    peerUnmuteOf: (name: string) => `${name} kişisinin seslerini aç`,
    count: (count: number, max: number) => `${count}/${max} ses`,
    add: "Ses ekle",
    packFull: "Bu Space'in ses paketi dolu (48). Yenisini eklemek için birini kaldır.",
    edit: (name: string) => `Düzenle: ${name}`,
    remove: (name: string) => `Kaldır: ${name}`,
    removeTitle: (name: string) => `${name} kaldırılsın mı?`,
    removeDetail: "Ses herkes için paketten çıkar, yeri boşalır.",
    removeConfirm: "Sesi kaldır",
    removed: "Ses kaldırıldı",
    addedBy: (name: string) => `Ekleyen: ${name}`,
    kilobytes: (value: string) => `${value} KB`,
    addTitle: "Ses ekle",
    editTitle: "Sesi düzenle",
    chooseFile: "Ses dosyası seç",
    chooseOther: "Başka dosya seç",
    trim: "Kalacak kısım",
    trimStart: "Başlangıç",
    trimEnd: "Bitiş",
    selection: (seconds: string) => `${seconds} sn seçili`,
    name: "Ad",
    namePlaceholder: "Sesine bir ad ver",
    nameInvalid: "1-32 karakter kullan.",
    emoji: "Emoji",
    emojiInvalid: "Tek bir emoji kullan.",
    previewUpload: "Önce dinle",
    stopUpload: "Durdur",
    save: "Kaydet",
    reading: "Dosya okunuyor",
    decoding: "Ses kontrol ediliyor",
    saving: "Sesin hazırlanıyor",
    added: "Ses eklendi",
    saved: "Ses kaydedildi",
    errorMessage: (code: string): string => commandErrorMessage("tr", code),
    default: {
      airhorn: "Korna",
      rimshot: "Davul vuruşu",
      sadTrombone: "Hüzünlü trombon",
      crickets: "Cırcır böcekleri",
      recordScratch: "Plak cızırtısı",
      applause: "Alkış",
      bonk: "Tonk",
      bassDrop: "Bas düşüşü",
      wow: "Vay",
      laughTrack: "Kahkaha",
      ding: "Ding",
      failBuzzer: "Hata zili",
      drumroll: "Davul gümbürtüsü",
      crowdCheer: "Kalabalık tezahüratı",
    },
  },
};
