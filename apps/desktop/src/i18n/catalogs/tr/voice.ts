// Turkish catalog mirror of ../en/voice.ts (see that file's own doc).

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../types";

export const voiceMessages: MessageCatalog["voice"] = {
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
  muted: "Sesi kapalı",
  deafened: "Sessiz",
  listening: "Dinliyor",
  linkConnecting: "Bağlanıyor…",
  linkReconnecting: "Yeniden bağlanıyor…",
  linkRelayed: (name: string) =>
    `${name} ile doğrudan değil, bir aktarıcı üzerinden bağlısın; ses gecikebilir.`,
  blocked: "Engellendi",
  blockedHint: "Onu engelledin, bu yüzden sesini duymazsın.",

  // Voice stage.
  stageMeta: (count: number) => `Ses · ${count} bağlı`,
  invite: "Davet et",
  chat: "Sohbet",
  openChat: (channel: string) => `Sohbet: #${channel} kanalını aç`,
  nowSpeaking: "Şimdi konuşan",
  live: "Canlı",
  liveFor: (minutes: number) =>
    minutes === 0 ? "Bir dakikadan kısa süredir canlı" : `${minutes} dakikadır canlı`,
  inCallFor: (minutes: number) =>
    minutes === 0
      ? "Bir dakikadan kısa süredir görüşmede"
      : `${minutes} dakikadır görüşmede`,
  stageMetaLoading: "Ses",
  kickerChannel: (number: string) => `SK ${number}`,
  kickerVoice: "Ses",
  participantsError: "Bu kanalda kimlerin olduğu yüklenemedi.",
  linkCountsList: (direct: number, relayed: number) =>
    relayed === 0 ? `${direct} doğrudan` : `${direct} doğrudan, ${relayed} aktarıcı`,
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
  pathRelayed: "Aktarıcı üzerinden",
  pathRelayedRtt: (ms: number) => `Aktarıcı üzerinden · ${ms} ms`,
  pathRelayShort: "Aktarıcı",
  pathRelayShortRtt: (ms: number) => `Aktarıcı · ${ms} ms`,
  viaRelay: "Aktarıcıyla",
  relayedTag: "Aktarılıyor",
  relayNote: "Doğrudan değil, bir aktarıcı üzerinden bağlı; ses gecikebilir.",
  emptyTitle: "Henüz kimse yok.",
  emptyDescription: "Başlatmak için katıl.",
  joinVoice: "Sese katıl",
  callControls: "Görüşme denetimleri",
  leaveShort: "Ayrıl",
  youAreMuted: "Sesin kapalı",
  mutedHint: "sesin kapalı",
  holdToSpeak: "konuşmak için basılı tut",
  modeKey: "Mod",
  noiseSuppressionKey: "Gürültü engelleme",
  noiseSuppressionOn: "açık",
  voiceActivityOn: "Ses etkinliği · bas-konuş kapalı",
  linkCounts: (direct: number, relayed: number) =>
    relayed === 0 ? `${direct} doğrudan` : `${direct} doğrudan · ${relayed} aktarıcı`,

  // Voice session (context column).
  sessionTitle: "Ses oturumu",
  sessionPeople: (count: number) => `${count} kişi`,
  linksTitle: "Bağlantılar",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "bağlı",
  perPeerHeading: "Eş başına",
  yourAudioHeading: "Senin sesin",
  latencyKey: "Gecikme",
  nodeLabel: (code: string) => `D\u00dc\u011e\u00dcM ${code}`,
  connectionHeading: "Bağlantı",
  audioHeading: "Ses",
  joinedAt: (time: string) => `Katıldı: ${time}`,
  relayNoticeTitle: "Aktarıcı üzerinden",

  // Şifreleme ifadeleri (sahip kararı 2026-09-26): kavramların çizdiği yerde, yalnızca doğruysa.
  // Protokol sabiti (hub-audio src/live_codec.rs): Opus, mono, 48 kHz; bit hızı gösterilmez.
  codec: "Opus 48 kHz",
  codecCode: "opus · 48 kHz",
  e2eeShort: "E2EE",
  e2eeLong: "Uçtan uca şifreli",
  e2eeAudioShort: "E2EE ses",
  e2eeAudio: "Uçtan uca şifreli ses",
  e2eeTopic: "uçtan uca şifreli",
  e2eeWord: "Şifreli",
  e2eeVoiceHint: "Ses uçtan uca şifreli",
  sealedRelays: "Aktarıcılar yalnızca mühürlü paketleri iletir",
  relayNodeHint: "Aktarıcı · yalnızca şifreli paketleri iletir",
  tileRelayHint: (look: "night" | "lens") =>
    look === "night"
      ? "Henüz doğrudan yol yok · ses uçtan uca şifreli kalır"
      : "Henüz doğrudan yol yok. Ses uçtan uca şifreli kalır.",
  panelRelayHintSealed: (name: string) =>
    `${name} ile henüz doğrudan yol yok — ses bir aktarıcıdan geçer ve uçtan uca şifreli kalır`,
  sessionRelayLead: (names: readonly string[], locale: string, look: "relay" | "lens") => {
    const list = new Intl.ListFormat(locale, { type: "conjunction" }).format(names);
    return look === "lens"
      ? `${list}, doğrudan bir yol açılana kadar bir aktarıcı üzerinden bağlı.`
      : `${list}, bir aktarıcı üzerinden bağlı.`;
  },
  sessionRelayBody: (look: "relay" | "lens") =>
    look === "lens"
      ? "Ses uçtan uca şifreli kalır."
      : "Ses uçtan uca şifreli kalır; aktarıcı okuyamadığı paketleri iletir.",

  // Voice panel.
  panelLabel: "Ses",
  connected: "Ses bağlandı",
  joining: "Bağlanıyor…",
  connectedNoAudio: "Ses olmadan bağlı",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Ses sahnesini aç`,
  relayChip: (count: number) => `${count} aktarıcı`,
  relayedChip: (count: number) => `${count} aktarılan`,
  relayPeer: (name: string) => `${name} aktarıcıyla`,
  pttShort: "Bas-konuş",
  pingLabel: (ms: number) => `Bu görüşmedeki en yavaş gidiş-dönüş: ${ms} ms`,
  pingHint: "Bu cihaz ile görüşmedeki diğerleri arasındaki en yavaş gidiş-dönüş süresi.",
  relayChipLabel: (count: number) => `${count} katılımcı bir aktarıcı üzerinden bağlı`,
  relayChipHint: "Doğrudan değil, bir aktarıcı üzerinden bağlı; ses gecikebilir.",
  mute: "Sesini kapat",
  deafen: "Gelen sesi kapat",
  settings: "Ses ayarları",
  closeSettings: "Ses ayarlarını kapat",
  pushToTalkHint: (key: string) => `Bas-konuş: ${key} tuşunu basılı tut`,
  transmitting: "Yayında",
  retryMedia: "Yeniden dene",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => `${count} kişiye ses aktarılıyor`,
  tryAnotherRoute: "Başka bir yol dene",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Bu görüşme dolu (75 kişi).";
      case "full_capacity":
        return "Bu görüşme dolu: üyelerin bağlantıları daha fazla kişiyi taşıyamıyor.";
      case "needs_update":
        return "Daha fazla kişinin katılabilmesi için bu görüşmedeki birinin Yappers'ı güncellemesi gerekiyor.";
      case "struggling":
        return "Bağlantın zorlanıyor: aynı anda daha az kişiyi duyuyorsun.";
      case "reconnecting":
        return "Ses yeniden bağlanıyor…";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => {
    switch (code) {
      case "unsupported":
        return "Bu cihazda sesli sohbet henüz desteklenmiyor.";
      case "device_unavailable":
        return "Mikrofonun veya hoparlörün kullanılamıyor. Başka bir cihaz seç.";
      case "permission_denied":
        return "Yappers'ın mikrofonunu kullanma izni yok. Sistemin gizlilik ayarlarından mikrofon erişimine izin ver, sonra yeniden dene.";
      case "device_busy":
        return "Ses cihazını başka bir uygulama kullanıyor. O uygulamayı kapat veya başka bir cihaz seç.";
      case "audio_failed":
        return "Ses çalışmayı durdurdu. Yeniden dene veya başka bir cihaz seç.";
      case "session_busy":
        return "Sesini bir arama kullanıyor. Aramayı bitir, sonra yeniden dene.";
      case "media_ended":
        return "Sesli sohbetin sesi durdu. Cihazlarını yeniden bağlamak için yeniden dene.";
    }
  },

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
  pushToTalkOff: "Bir tuş kullanmak için Bas-konuş'u seç.",
  recordKey: "Bir tuş seç",
  recordingKey: "Bir tuşa bas… (Esc iptal eder)",
  clearKey: "Temizle",
  globalShortcut: "Yappers odakta değilken de",
  globalShortcutHint: "Bu tuş kullanımdayken diğer uygulamalar onu almaz.",
  globalShortcutActive: "Bir ses kanalındayken her uygulamada çalışır.",
  globalShortcutFailed: (key: string) =>
    `${key} tüm uygulamalar için kaydedilemedi; bas-konuş yalnızca Yappers odaktayken çalışıyor. Yeniden denemek için başka bir tuş seç.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Shift",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Backquote":
        return "Esc altındaki tuş";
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
  participantVolume: "Ses seviyesi",
  participantVolumeValue: (percent: number) => `%${percent}`,
  muteForMe: "Benim için sustur",
  unmuteForMe: "Benim için sesini aç",
  mutedForMe: "Senin için susturuldu",
  volumeNotKept: "Bu ses seviyesi şimdi geçerli, ama bu cihaza kaydedilemedi.",
  volumeRefused: "Ses seviyesi değiştirilemedi.",

  // Yapay zekâ gürültü engelleme ve mikrofon testi (deneme turu 1, T17 ve T27), ses ayarlarında.
  aiNoiseSuppression: "Yapay zekâ gürültü engelleme",
  aiNoiseSuppressionHint:
    "Sesin gönderilmeden önce mikrofonundaki klavye tıkırtısını, vantilatör gibi arka plan gürültülerini ayıklar. Bu cihazda çalışır.",
  micTestTitle: "Mikrofon testi",
  micTestDescription:
    "Mikrofonunun ne kadar yüksek olduğunu görmek için konuş. Burada söylediklerin kimseye gönderilmez.",
  micLevel: "Giriş düzeyi",
  micTestStarting: "Mikrofon başlatılıyor…",
  micTestListening: "Mikrofonun dinleniyor.",
  micTestInCall: "Bir görüşmedesin, bu yüzden gösterge görüşmedeki mikrofonunu gösterir.",
  micTestMuted: "Görüşmede sesin kapalı, bu yüzden hiçbir şey gönderilmez ve gösterge kıpırdamaz.",
  micTestFailed: "Mikrofon testi cihazlarını kullanamadı.",
  inputSensitivity: "Giriş duyarlılığı",
  inputSensitivityHint:
    "Göstergedeki çizgiden daha sessiz sesler gönderilmez. Her şeyi göndermek için kapalı bırak.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Kapalı" : `%${percent}`),
  hearMyself: "Kendimi duy",
  hearMyselfHint:
    "İşlenmiş mikrofon sesini hoparlörden çalar; gürültü engellemeyi değerlendirebilirsin. Yankıyı önlemek için kulaklık kullan.",
  hearMyselfInCall: "Mikrofonunu kullanan bir görüşme sürerken kullanılamaz.",
};
