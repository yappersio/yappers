// Turkish catalog mirror of ../en/voice.ts (see that file's own doc).

import type { ScopedVoiceMediaError } from "../../../bridge/scopedVoiceBridge";
import type { MessageCatalog } from "../../types";

export const voiceMessages: MessageCatalog["voice"] = {
  // Channel sidebar.
  joinChannel: (name: string) => `${name} ses kanalına katıl`,
  connectedChannel: (name: string) => `${name} ses kanalı, bağlı`,
  joiningChannel: (name: string) => `${name} ses kanalına katılınıyor…`,
  participantsLabel: (name: string) => `${name} kanalındakiler`,
  channelSettingsFor: (name: string) => `${name} kanal ayarları`,
  you: "Sen",
  speaking: "Konuşuyor",
  muted: "Sesi kapalı",
  deafened: "Sağırlaştırıldı",
  linkConnecting: "Bağlanıyor…",
  linkReconnecting: "Yeniden bağlanıyor…",
  linkRelayed: (name: string) =>
    `${name} ile doğrudan değil, bir aktarıcı üzerinden bağlısın; ses gecikebilir.`,
  voiceChannelPrompt: "Bu bir ses kanalı. Kanal listesinden katıl.",

  // Voice panel.
  panelLabel: "Ses",
  connected: "Ses bağlandı",
  joining: "Bağlanıyor…",
  connectedNoAudio: "Ses olmadan bağlı",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  mute: "Sesini kapat",
  deafen: "Sağırlaştır",
  leave: "Bağlantıyı kes",
  settings: "Ses ayarları",
  pushToTalkHint: (key: string) => `Bas-konuş: ${key} tuşunu basılı tut`,
  transmitting: "Yayında",
  retryMedia: "Yeniden dene",
  mediaError: (code: ScopedVoiceMediaError): string => {
    switch (code) {
      case "unsupported":
        return "Bu cihazda sesli sohbet henüz desteklenmiyor.";
      case "device_unavailable":
        return "Mikrofonun veya hoparlörün kullanılamıyor. Başka bir cihaz seç.";
      case "permission_denied":
        return "Hub'ın mikrofonunu kullanma izni yok. Sistemin gizlilik ayarlarından mikrofon erişimine izin ver, sonra yeniden dene.";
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

  // Devices and push-to-talk (panel popover and settings section).
  inputDevice: "Giriş cihazı",
  outputDevice: "Çıkış cihazı",
  systemDefault: "Sistem varsayılanı",
  defaultDevice: (name: string) => `${name} (varsayılan)`,
  unnamedDevice: "Adsız cihaz",
  devicesLoading: "Ses cihazları yükleniyor…",
  inputMode: "Giriş modu",
  voiceActivity: "Ses etkinliği",
  pushToTalk: "Bas-konuş",
  pushToTalkKey: "Bas-konuş tuşu",
  recordingKey: "Bir tuşa bas… (Esc iptal eder)",
  recordKeyLabel: (key: string) => `Bas-konuş tuşu: ${key}. Tuşu değiştir`,
  globalShortcut: "Hub odakta değilken de",
  globalShortcutHint: "Bu tuş kullanımdayken diğer uygulamalar onu almaz.",
  globalShortcutActive: "Bir ses kanalındayken her uygulamada çalışır.",
  globalShortcutFailed: (key: string) =>
    `${key} tüm uygulamalar için kaydedilemedi; bas-konuş yalnızca Hub odaktayken çalışıyor. Yeniden denemek için başka bir tuş seç.`,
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
};
