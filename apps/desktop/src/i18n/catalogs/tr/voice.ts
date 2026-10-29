import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/voice.ts (see that file's own doc).

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../types";

export const voiceMessages: MessageCatalog["voice"] = {
  collapseCall: "Aramayı küçült",
  expandCall: "Aramayı büyüt",
  joinWithCamera: "Kamerayla katıl",
  joinVideo: "Görüntülü aramaya katıl",
  previousCameras: "Önceki",
  nextCameras: "Sonraki",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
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
  deafened: "Ses kapalı",
  listening: "Dinliyor",
  linkConnecting: "Bağlanıyor…",
  linkReconnecting: "Yeniden bağlanıyor…",
  linkRelayed: (name: string) =>
    `${name} sunucu üzerinden; ses gecikebilir.`,
  blocked: "Engellendi",
  blockedHint: "Onu engelledin, bu yüzden sesini duymazsın.",

  // Voice stage.
  stageMeta: (count: number) => `Ses · ${count} bağlı`,
  stageMetaHere: (count: number) => `Ses · ${count} kişi burada`,
  invite: "Davet et",
  chat: "Sohbet",
  openChat: (channel: string) => `Sohbet: #${channel} kanalını aç`,
  nowSpeaking: "Şimdi konuşan",
  live: "Canlı",
  liveFor: (minutes: number) =>
    minutes === 0 ? "Bir dakikadan az süredir canlı" : `${minutes} dakikadır canlı`,
  inCallFor: (minutes: number) =>
    minutes === 0
      ? "Bir dakikadan az süredir seste"
      : `${minutes} dakikadır seste`,
  stageMetaLoading: "Ses",
  kickerChannel: (number: string) => `SK ${number}`,
  kickerVoice: "Ses",
  participantsError: "Bu kanalda kimlerin olduğu yüklenemedi.",
  linkCountsList: (direct: number, relayed: number) =>
    relayed === 0 ? `${direct} doğrudan` : `${direct} doğrudan, ${relayed} sunucu`,
  onThisLine: (names: readonly string[], more: number, locale: string) => {
    const list = new Intl.ListFormat(locale, { type: "conjunction" }).format(
      more > 0 ? [...names, `${more} kişi daha`] : names,
    );
    return `${list} bu hatta`;
  },
  rttShort: (ms: number) => `${ms} ms`,
  rttAfterDot: (ms: number) => ` · ${ms} ms`,
  pathSelf: "Bu cihaz",
  pathDirect: "Doğrudan",
  pathDirectRtt: (ms: number) => `Doğrudan · ${ms} ms`,
  pathRelayed: "Sunucu üzerinden",
  pathRelayedRtt: (ms: number) => `Sunucu üzerinden · ${ms} ms`,
  pathRelayShort: "Sunucu",
  pathRelayShortRtt: (ms: number) => `Sunucu · ${ms} ms`,
  viaRelay: "Sunucuyla",
  relayedTag: "Sunucudan",
  relayNote: "Sunucu üzerinden; ses gecikebilir.",
  emptyTitle: "Henüz kimse yok.",
  emptyDescription: "Başlamak için katıl.",
  joinVoice: "Sese katıl",
  callControls: "Ses kontrolleri",
  leaveShort: "Çık",
  youAreMuted: "Mikrofonun kapalı",
  mutedHint: "mikrofonun kapalı",
  holdToSpeak: "konuşmak için basılı tut",
  modeKey: "Mod",
  noiseSuppressionKey: "Gürültü engelleme",
  noiseSuppressionOn: "açık",
  voiceActivityOn: "Ses etkinliği · bas-konuş kapalı",
  linkCounts: (direct: number, relayed: number) =>
    relayed === 0 ? `${direct} doğrudan` : `${direct} doğrudan · ${relayed} sunucu`,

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
  relayNoticeTitle: "Sunucu üzerinden",

  // Şifreleme ifadeleri (sahip kararı 2026-09-26): kavramların çizdiği yerde, yalnızca doğruysa.
  // Protokol sabiti (hub-audio src/live_codec.rs): Opus, mono, 48 kHz; bit hızı gösterilmez.
  codec: "Opus 48 kHz",
  codecCode: "opus · 48 kHz",
  relayNodeHint: "Sunucu · sesini duyamaz",
  tileRelayHint: (look: "night" | "lens") =>
    look === "night"
      ? "Sunucu üzerinden · yine uçtan uca şifreli"
      : "Sunucu üzerinden. Yine uçtan uca şifreli.",
  panelRelayHintSealed: (name: string) =>
    `${name} sunucu üzerinden; ses uçtan uca şifreli kalır`,
  sessionRelayLead: (names: readonly string[], locale: string, look: "relay" | "lens") => {
    const list = new Intl.ListFormat(locale, { type: "conjunction" }).format(names);
    return look === "lens"
      ? `${list}, şimdilik sunucu üzerinden bağlı.`
      : `${list}, sunucu üzerinden bağlı.`;
  },
  sessionRelayBody: (look: "relay" | "lens") =>
    look === "lens"
      ? "Ses uçtan uca şifreli kalır."
      : "Ses uçtan uca şifreli kalır; sunucu duyamaz.",

  // Voice panel.
  panelLabel: "Ses",
  connected: "Ses bağlandı",
  joining: "Bağlanıyor…",
  connectedNoAudio: "Ses olmadan bağlı",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Ses sahnesini aç`,
  relayChip: (count: number) => `${count} sunucu`,
  relayedChip: (count: number) => `${count} sunucu üzerinden`,
  relayPeer: (name: string) => `${name} sunucu üzerinden`,
  pttShort: "Bas-konuş",
  pingLabel: (ms: number) => `Buradaki en yüksek gecikme: ${ms} ms`,
  pingHint: "Bu aramadaki en yüksek gecikme.",
  relayChipLabel: (count: number) => `${count} kişi sunucu üzerinden bağlı`,
  relayChipHint: "Sunucu üzerinden; ses gecikebilir.",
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
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("tr", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("tr", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Giriş cihazı",
  outputDevice: "Çıkış cihazı",
  systemDefault: "Sistem varsayılanı",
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
};
